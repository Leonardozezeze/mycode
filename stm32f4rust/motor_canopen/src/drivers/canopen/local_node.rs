//! 本机 CANopen 节点，负责对象字典、NMT 状态、心跳和复位。

use core::future::pending;

use canopen_rs::{
    Address, NmtState, Node, NodeId, ObjectDictionary, TxFrame, Value, nmt, sdo, transport::cob_id,
};
use embassy_stm32::can::Frame;
use embassy_time::{Duration, Instant, Timer};

use super::config::CANOPEN_NODE_ID;

const PRODUCER_HEARTBEAT_TIME: Address = Address::new(0x1017, 0);
const ACTUATOR_DISTANCE: Address = Address::new(0x2000, 0);

pub(super) struct LocalNode<const N: usize> {
    node: Node<N>,
    default_dictionary: fn() -> ObjectDictionary<N>,
    heartbeat_deadline: Option<Instant>,
}

impl<const N: usize> LocalNode<N> {
    pub(super) fn new(default_dictionary: fn() -> ObjectDictionary<N>) -> Self {
        Self {
            node: Self::build_node(default_dictionary()),
            default_dictionary,
            heartbeat_deadline: None,
        }
    }

    pub(super) fn boot(&mut self) -> Frame {
        let boot = self.node.boot();
        self.schedule_heartbeat();
        can_frame(boot)
    }

    pub(super) async fn wait_heartbeat(&self) {
        let Some(deadline) = self.heartbeat_deadline else {
            pending().await
        };
        if Instant::now() < deadline {
            Timer::at(deadline).await;
        }
    }

    pub(super) fn heartbeat(&mut self) -> Frame {
        self.schedule_heartbeat();
        can_frame(self.node.heartbeat())
    }

    pub(super) fn set_actuator_distance(&mut self, distance_mm: f32) -> Option<Frame> {
        if !distance_mm.is_finite() || !(0.0..=30.0).contains(&distance_mm) {
            return None;
        }
        self.node
            .od_mut()
            .set(ACTUATOR_DISTANCE, Value::Real32(distance_mm))
            .ok()?;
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
            self.node = Self::build_node((self.default_dictionary)());
            return Some(self.boot());
        }
        if let Some(address) = self.node.take_written_object() {
            if address == PRODUCER_HEARTBEAT_TIME {
                self.schedule_heartbeat();
            }
            if (0x1400..=0x1bff).contains(&address.index) {
                self.node.configure_pdos_from_od();
            }
        }
        reply.map(can_frame)
    }

    fn build_node(od: ObjectDictionary<N>) -> Node<N> {
        let node_id = NodeId::new(CANOPEN_NODE_ID).expect("CANopen node ID");
        let mut node = Node::new(node_id, od);
        node.configure_pdos_from_od();
        node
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
