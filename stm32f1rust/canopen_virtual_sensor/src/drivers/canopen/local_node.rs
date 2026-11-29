//! 本机 CANopen 节点，负责对象字典、NMT 状态、心跳和传感器 TPDO。

use canopen_rs::{
    Address, NmtCommand, NmtState, Node, NodeId, ObjectDictionary, TxFrame, Value, nmt, sdo,
    transport::cob_id,
};
use embassy_stm32::can::Frame;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use embassy_time::{Duration, Instant};

use super::config::CANOPEN_NODE_ID;
use crate::comm::virtual_sensor::VirtualSensor;

const PRODUCER_HEARTBEAT_TIME: Address = Address::new(0x1017, 0);
const TPDO1_COB_ID: Address = Address::new(0x1800, 1);
const TPDO1_EVENT_TIME: Address = Address::new(0x1800, 5);
const IMPURITY_RATIO: Address = Address::new(0x2000, 0);
const BROKEN_RATIO: Address = Address::new(0x2001, 0);

pub(super) type SharedLocalNode = Mutex<CriticalSectionRawMutex, LocalNode<17>>;

pub(super) struct LocalNode<const N: usize> {
    node: Node<N>,
    default_dictionary: fn() -> ObjectDictionary<N>,
    heartbeat_deadline: Option<Instant>,
    sensor: VirtualSensor,
}

impl<const N: usize> LocalNode<N> {
    pub(super) fn new(default_dictionary: fn() -> ObjectDictionary<N>) -> Self {
        Self {
            node: Self::build_node(default_dictionary()),
            default_dictionary,
            heartbeat_deadline: None,
            sensor: VirtualSensor::new(),
        }
    }

    pub(super) fn boot(&mut self) -> Frame {
        self.update_sensor_objects();
        let boot = self.node.boot();
        self.schedule_heartbeat();
        can_frame(boot)
    }

    pub(super) fn heartbeat_deadline(&self) -> Option<Instant> {
        self.heartbeat_deadline
    }

    pub(super) fn heartbeat(&mut self) -> Frame {
        self.schedule_heartbeat();
        can_frame(self.node.heartbeat())
    }

    pub(super) fn sensor_period(&self) -> Duration {
        match self.node.od().read(TPDO1_EVENT_TIME) {
            Ok(Value::Unsigned16(ms)) if ms != 0 => Duration::from_millis(u64::from(ms)),
            _ => panic!("TPDO1 requires a nonzero event timer"),
        }
    }

    pub(super) fn sample_sensor(&mut self) -> Option<Frame> {
        self.sensor.update();
        self.update_sensor_objects();
        self.node.tpdo(0).map(can_frame)
    }

    pub(super) fn on_frame(&mut self, frame: &Frame) -> Option<Frame> {
        if frame.header().rtr() {
            return None;
        }
        let id = cob_id(frame)?;
        let data = frame.data();
        // Node 会接受带额外字节的 NMT，并对短 SDO 补零。这里检查标准帧长度。
        if (id == nmt::NMT_COMMAND_COB_ID && data.len() != 2)
            || (id == sdo::request_cob_id(self.node.node_id()) && data.len() != 8)
        {
            return None;
        }

        let reply = self.node.on_frame(id, data);
        if self.node.state() == NmtState::Initialising {
            if id == nmt::NMT_COMMAND_COB_ID && data[0] == NmtCommand::ResetNode as u8 {
                self.sensor = VirtualSensor::new();
            }
            self.node = Self::build_node((self.default_dictionary)());
            return Some(self.boot());
        }
        if self.node.take_written_object() == Some(PRODUCER_HEARTBEAT_TIME) {
            self.schedule_heartbeat();
        }
        reply.map(can_frame)
    }

    fn build_node(mut od: ObjectDictionary<N>) -> Node<N> {
        let node_id = NodeId::new(CANOPEN_NODE_ID).expect("CANopen node ID");
        // EDS 生成时 $NODEID 按 0 解析，在这里应用实际的节点地址。
        let Ok(Value::Unsigned32(base)) = od.read(TPDO1_COB_ID) else {
            panic!("missing or invalid TPDO1 COB-ID");
        };
        od.set(
            TPDO1_COB_ID,
            Value::Unsigned32(base + u32::from(node_id.raw())),
        )
        .expect("TPDO1 COB-ID type");
        let mut node = Node::new(node_id, od);
        node.configure_pdos_from_od();
        node
    }

    fn update_sensor_objects(&mut self) {
        let rates = self.sensor.rates();
        let od = self.node.od_mut();
        od.set(IMPURITY_RATIO, Value::Real32(rates.impurity))
            .expect("impurity ratio object");
        od.set(BROKEN_RATIO, Value::Real32(rates.broken))
            .expect("broken ratio object");
    }

    fn schedule_heartbeat(&mut self) {
        self.heartbeat_deadline = match self.node.od().read(PRODUCER_HEARTBEAT_TIME) {
            Ok(Value::Unsigned16(ms)) if ms != 0 => {
                Some(Instant::now() + Duration::from_millis(u64::from(ms)))
            }
            _ => None,
        };
    }
}

fn can_frame(frame: TxFrame) -> Frame {
    Frame::new_standard(frame.cob_id, frame.data()).expect("CANopen produced an invalid CAN frame")
}
