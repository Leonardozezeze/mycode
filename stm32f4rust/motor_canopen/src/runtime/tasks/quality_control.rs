//! TPDO 质量信号到 CANopen 电机速度目标的可切换控制任务。

use canopen_rs::NodeId;
use core::sync::atomic::{AtomicBool, Ordering};
use embassy_futures::select::{Either3, select3};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Duration, Instant, Ticker, Timer};

use crate::{
    comm::quality::QualitySample,
    control::quality::QualityController,
    drivers::{
        canopen::Canopen,
        uart::{UartLink, uart_print},
        ytch::{DriveError, YtchDrive},
    },
};

const MOTOR_NODE_ID: u8 = 0x01;
const PROFILE_VELOCITY: i8 = 3;
const CONTROL_PERIOD: Duration = Duration::from_secs(1);
const TPDO_TIMEOUT: Duration = Duration::from_secs(2);

static AUTO_MODE: AtomicBool = AtomicBool::new(false);
static AUTO_MODE_CHANGED: Signal<CriticalSectionRawMutex, ()> = Signal::new();

pub fn set_auto_mode(enabled: bool) {
    AUTO_MODE.store(enabled, Ordering::Release);
    AUTO_MODE_CHANGED.signal(());
    super::actuator_task::set_automatic(enabled);
}

fn auto_mode_enabled() -> bool {
    AUTO_MODE.load(Ordering::Acquire)
}

#[embassy_executor::task]
pub async fn quality_control_task(canopen: &'static Canopen, uart: &'static UartLink) {
    let node = NodeId::new(MOTOR_NODE_ID).expect("valid motor node ID");
    let drive = YtchDrive::new(canopen, node).expect("motor node must not be the local node");
    let mut controller = QualityController::new();
    let mut latest_sample: Option<(QualitySample, Instant)> = None;
    let mut enabled = false;
    let mut ticker = Ticker::every(CONTROL_PERIOD);

    if auto_mode_enabled() {
        enabled = start_motor(&drive, uart).await;
    }

    loop {
        match select3(
            ticker.next(),
            AUTO_MODE_CHANGED.wait(),
            canopen.wait_quality_sample(),
        )
        .await
        {
            Either3::First(()) if enabled => {
                let Some((sample, received_at)) = latest_sample else {
                    if let Err(error) = drive.set_speed(0).await {
                        stop_after_error(&drive, uart, error).await;
                        enabled = false;
                        set_auto_mode(false);
                    }
                    continue;
                };
                if Instant::now().duration_since(received_at) > TPDO_TIMEOUT {
                    controller.reset();
                    if let Err(error) = drive.set_speed(0).await {
                        stop_after_error(&drive, uart, error).await;
                        enabled = false;
                        set_auto_mode(false);
                    }
                    continue;
                }

                let Some(targets) = controller.targets(sample) else {
                    stop_after_error(&drive, uart, DriveError::InvalidControlInput).await;
                    enabled = false;
                    set_auto_mode(false);
                    continue;
                };
                if let Err(error) = drive.set_speed(targets.motor_speed_setpoint as i32).await {
                    stop_after_error(&drive, uart, error).await;
                    enabled = false;
                    set_auto_mode(false);
                } else {
                    super::actuator_task::set_target_mm(targets.actuator_position_mm);
                }
            }
            Either3::First(()) => {}
            Either3::Second(()) => {
                let requested = auto_mode_enabled();
                if requested == enabled {
                    continue;
                }
                if requested {
                    enabled = start_motor(&drive, uart).await;
                } else {
                    controller.reset();
                    if enabled {
                        if let Err(error) = stop_motor(&drive).await {
                            let _ = uart_print!(uart, "automode off: {error}\r\n");
                        } else {
                            let _ = uart_print!(uart, "automode off: motor stopped\r\n");
                        }
                    }
                    enabled = false;
                }
            }
            Either3::Third(sample) => latest_sample = Some((sample, Instant::now())),
        }
    }
}

async fn start_motor(drive: &YtchDrive<'_>, uart: &UartLink) -> bool {
    let result = async {
        drive.start()?;
        Timer::after(Duration::from_millis(100)).await;
        drive.set_mode(PROFILE_VELOCITY).await?;
        drive.set_speed(0).await?;
        drive.enable().await
    }
    .await;

    match result {
        Ok(()) => {
            let _ = uart_print!(uart, "automode on: motor node 0x01 enabled\r\n");
            true
        }
        Err(error) => {
            let _ = uart_print!(uart, "automode on failed: {error}\r\n");
            if let Err(disable_error) = drive.disable().await {
                let _ = uart_print!(uart, "motor disable failed: {disable_error}\r\n");
            }
            set_auto_mode(false);
            false
        }
    }
}

async fn stop_after_error(drive: &YtchDrive<'_>, uart: &UartLink, error: DriveError) {
    let reported = match drive.disable().await {
        Ok(()) => error,
        Err(disable_error) => {
            let _ = uart_print!(uart, "motor disable failed: {disable_error}\r\n");
            disable_error
        }
    };
    let _ = uart_print!(uart, "automode stopped: {reported}\r\n");
}

async fn stop_motor(drive: &YtchDrive<'_>) -> Result<(), DriveError> {
    let zero_speed = drive.set_speed(0).await;
    let disable = drive.disable().await;
    zero_speed?;
    disable
}
