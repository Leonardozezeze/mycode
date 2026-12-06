//! YTCH 电机驱动器的 CANopen 对象和控制序列。

use core::fmt;

use canopen_rs::{Address, DataType, NodeId, Value};
use embassy_time::{Duration, Instant, Timer};

use crate::drivers::canopen::{Canopen, CanopenError, config::CANOPEN_NODE_ID};

const CONTROLWORD: Address = Address::new(0x6040, 0);
const STATUSWORD: Address = Address::new(0x6041, 0);
const MODE: Address = Address::new(0x6060, 0);
const MODE_DISPLAY: Address = Address::new(0x6061, 0);
const ACTUAL_POSITION: Address = Address::new(0x6064, 0);
const TARGET_POSITION: Address = Address::new(0x607a, 0);
const TARGET_SPEED: Address = Address::new(0x60ff, 0);
const ACTUAL_SPEED: Address = Address::new(0x2028, 0); // YTCH 厂商对象

const PROFILE_POSITION: i8 = 1;
const PROFILE_VELOCITY: i8 = 3;

const DISABLE_VOLTAGE: u16 = 0x0000;
const SHUTDOWN: u16 = 0x0006;
const ENABLE_OPERATION: u16 = 0x000f;
const FAULT_RESET: u16 = 0x0080;
const NEW_SET_POINT: u16 = 0x0010;
const CHANGE_IMMEDIATELY: u16 = 0x0020;
const RELATIVE_POSITION: u16 = 0x0040;

const STATE_MASK: u16 = 0x006f;
const FAULT_STATE_MASK: u16 = 0x004f;
const FAULT: u16 = 0x0008;
const SWITCH_ON_DISABLED: u16 = 0x0040;
const READY_TO_SWITCH_ON: u16 = 0x0021;
const OPERATION_ENABLED: u16 = 0x0027;
const SET_POINT_ACK: u16 = 0x1000;
const STATUS_TIMEOUT: Duration = Duration::from_millis(1_000);
const STATUS_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Debug)]
pub(crate) enum DriveError {
    Canopen(CanopenError),
    UnexpectedStatus(u16),
    WrongMode { expected: i8, actual: i8 },
    InvalidControlInput,
}

impl From<CanopenError> for DriveError {
    fn from(error: CanopenError) -> Self {
        Self::Canopen(error)
    }
}

impl fmt::Display for DriveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Canopen(CanopenError::TxQueueFull) => f.write_str("CAN TX queue full"),
            Self::Canopen(CanopenError::Timeout) => f.write_str("SDO timeout"),
            Self::Canopen(CanopenError::Abort(code)) => write!(f, "SDO abort 0x{code:08X}"),
            Self::Canopen(CanopenError::Protocol(error)) => write!(f, "SDO error: {error}"),
            Self::UnexpectedStatus(status) => write!(f, "unexpected statusword 0x{status:04X}"),
            Self::WrongMode { expected, actual } => {
                write!(f, "operation mode {actual}, expected {expected}")
            }
            Self::InvalidControlInput => f.write_str("invalid control input"),
        }
    }
}

pub struct YtchDrive<'a> {
    canopen: &'a Canopen,
    node: NodeId,
}

impl<'a> YtchDrive<'a> {
    pub fn new(canopen: &'a Canopen, node: NodeId) -> Option<Self> {
        (node != NodeId::BROADCAST && node.raw() != CANOPEN_NODE_ID)
            .then_some(Self { canopen, node })
    }

    pub fn start(&self) -> Result<(), DriveError> {
        self.canopen.start_node(self.node)?;
        Ok(())
    }

    pub async fn enable(&self) -> Result<(), DriveError> {
        let status = self.status().await?;
        if status & STATE_MASK == OPERATION_ENABLED {
            return Ok(());
        }
        if status & FAULT_STATE_MASK == FAULT {
            self.write_controlword(DISABLE_VOLTAGE).await?;
            self.write_controlword(FAULT_RESET).await?;
            self.wait_status(FAULT_STATE_MASK, SWITCH_ON_DISABLED)
                .await?;
        }
        self.write_controlword(SHUTDOWN).await?;
        self.wait_status(STATE_MASK, READY_TO_SWITCH_ON).await?;
        self.write_controlword(ENABLE_OPERATION).await?;
        self.wait_status(STATE_MASK, OPERATION_ENABLED).await
    }

    pub async fn disable(&self) -> Result<(), DriveError> {
        self.write_controlword(DISABLE_VOLTAGE).await
    }

    pub async fn status(&self) -> Result<u16, DriveError> {
        match self
            .canopen
            .f_sdo()
            .read(self.node, STATUSWORD, DataType::Unsigned16)
            .await?
        {
            Value::Unsigned16(status) => Ok(status),
            _ => Err(CanopenError::Protocol(canopen_rs::Error::TypeMismatch).into()),
        }
    }

    pub async fn set_mode(&self, mode: i8) -> Result<(), DriveError> {
        self.canopen
            .f_sdo()
            .write(self.node, MODE, Value::Integer8(mode))
            .await?;
        Ok(())
    }

    pub async fn speed(&self) -> Result<i32, DriveError> {
        self.read_i32(ACTUAL_SPEED).await
    }

    pub async fn set_speed(&self, speed: i32) -> Result<(), DriveError> {
        self.require_mode(PROFILE_VELOCITY).await?;
        self.canopen
            .f_sdo()
            .write(self.node, TARGET_SPEED, Value::Integer32(speed))
            .await?;
        Ok(())
    }

    pub async fn position(&self) -> Result<i32, DriveError> {
        self.read_i32(ACTUAL_POSITION).await
    }

    pub async fn set_position(&self, position: i32, relative: bool) -> Result<(), DriveError> {
        self.require_mode(PROFILE_POSITION).await?;
        let status = self.status().await?;
        if status & STATE_MASK != OPERATION_ENABLED {
            return Err(DriveError::UnexpectedStatus(status));
        }

        let mut controlword = ENABLE_OPERATION | CHANGE_IMMEDIATELY;
        if relative {
            controlword |= RELATIVE_POSITION;
        }
        // 位 4 需要上升沿。先确认驱动器就绪，再写入并触发新目标。
        self.write_controlword(controlword).await?;
        self.wait_status(STATE_MASK | SET_POINT_ACK, OPERATION_ENABLED)
            .await?;
        self.canopen
            .f_sdo()
            .write(self.node, TARGET_POSITION, Value::Integer32(position))
            .await?;
        self.write_controlword(controlword | NEW_SET_POINT).await?;
        self.wait_status(
            STATE_MASK | SET_POINT_ACK,
            OPERATION_ENABLED | SET_POINT_ACK,
        )
        .await?;
        self.write_controlword(controlword).await
    }

    async fn write_controlword(&self, value: u16) -> Result<(), DriveError> {
        self.canopen
            .f_sdo()
            .write(self.node, CONTROLWORD, Value::Unsigned16(value))
            .await?;
        Ok(())
    }

    async fn wait_status(&self, mask: u16, expected: u16) -> Result<(), DriveError> {
        let deadline = Instant::now() + STATUS_TIMEOUT;
        loop {
            let status = self.status().await?;
            if status & mask == expected {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(DriveError::UnexpectedStatus(status));
            }
            Timer::after(STATUS_POLL_INTERVAL).await;
        }
    }

    async fn require_mode(&self, expected: i8) -> Result<(), DriveError> {
        let Value::Integer8(actual) = self
            .canopen
            .f_sdo()
            .read(self.node, MODE_DISPLAY, DataType::Integer8)
            .await?
        else {
            return Err(CanopenError::Protocol(canopen_rs::Error::TypeMismatch).into());
        };
        if actual != expected {
            return Err(DriveError::WrongMode { expected, actual });
        }
        Ok(())
    }

    async fn read_i32(&self, address: Address) -> Result<i32, DriveError> {
        match self
            .canopen
            .f_sdo()
            .read(self.node, address, DataType::Integer32)
            .await?
        {
            Value::Integer32(value) => Ok(value),
            _ => Err(CanopenError::Protocol(canopen_rs::Error::TypeMismatch).into()),
        }
    }
}
