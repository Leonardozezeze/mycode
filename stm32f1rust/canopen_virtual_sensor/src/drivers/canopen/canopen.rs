//! CANopen 服务入口，负责启动任务、发送 NMT 和分流接收帧。

use canopen_rs::{NmtCommand, NodeId, nmt};
use core::future::pending;
use embassy_executor::Spawner;
use embassy_futures::select::{Either3, select3};
use embassy_stm32::can::{CanRx, Frame, enums::BusError, frame::Envelope};
use embassy_time::{Duration, Instant, Timer};
use static_cell::StaticCell;

use super::{
    FastSdo, Sdo,
    canopen_od::object_dictionary,
    config::CANOPEN_NMT_TX_TIMEOUT_MS,
    local_node::{LocalNode, SharedLocalNode},
    sdo_transport::SdoTransport,
    tasks,
};
use crate::drivers::can::CanLink;

#[derive(Debug)]
pub(crate) enum CanopenError {
    TxQueueFull,
    Timeout,
    Abort(u32),
    Protocol(canopen_rs::Error),
}

pub(crate) struct Canopen {
    link: &'static CanLink,
    sdo_transport: SdoTransport,
}

impl Canopen {
    pub(crate) const fn new(link: &'static CanLink) -> Self {
        Self {
            link,
            sdo_transport: SdoTransport::new(link),
        }
    }

    pub(crate) fn spawn(&'static self, spawner: Spawner, rx: CanRx<'static>) {
        static LOCAL_NODE: StaticCell<SharedLocalNode> = StaticCell::new();
        let local =
            LOCAL_NODE.init_with(|| SharedLocalNode::new(LocalNode::new(object_dictionary)));
        spawner
            .spawn(tasks::canopen_task(rx, self, local))
            .expect("failed to spawn CANopen task");
        spawner
            .spawn(tasks::tpdo_task(local, self.link))
            .expect("failed to spawn TPDO task");
    }

    pub(crate) fn f_sdo(&self) -> FastSdo<'_> {
        FastSdo::new(&self.sdo_transport)
    }

    pub(crate) fn sdo(&self) -> Sdo<'_> {
        Sdo::new(&self.sdo_transport)
    }

    /// 将 NMT Start 帧放入发送队列。
    pub(crate) fn start_node(&self, node: NodeId) -> Result<(), CanopenError> {
        let data = nmt::encode_command(NmtCommand::StartRemoteNode, node);
        let deadline = Instant::now() + Duration::from_millis(CANOPEN_NMT_TX_TIMEOUT_MS);
        send_timed_frame(self.link, nmt::NMT_COMMAND_COB_ID, &data, deadline)
    }

    pub(super) async fn run(&self, mut rx: CanRx<'_>, local: &SharedLocalNode) -> ! {
        let mut pending_local_tx = Some(local.lock().await.boot());

        loop {
            // 等待 RX 和定时器时释放节点锁，供 TPDO 任务更新对象字典。
            let heartbeat_deadline = local.lock().await.heartbeat_deadline();
            match select3(
                self.queue_local_frame(pending_local_tx),
                wait_heartbeat(heartbeat_deadline),
                rx.read(),
            )
            .await
            {
                Either3::First(()) => pending_local_tx = None,
                Either3::Second(()) => {
                    let frame = local.lock().await.heartbeat();
                    let _ = self.link.try_send(frame);
                }
                Either3::Third(event) => {
                    self.dispatch_receive(event, local, &mut pending_local_tx)
                        .await;
                }
            }
        }
    }

    async fn queue_local_frame(&self, frame: Option<Frame>) {
        match frame {
            Some(frame) => self.link.send(frame).await,
            None => pending().await,
        }
    }

    async fn dispatch_receive(
        &self,
        event: Result<Envelope, BusError>,
        local: &SharedLocalNode,
        pending_local_tx: &mut Option<Frame>,
    ) {
        let frame = match event {
            Ok(envelope) => envelope.frame,
            Err(error) => {
                self.link.record_bus_error(&error);
                return;
            }
        };
        if self.sdo_transport.on_response(&frame) {
            return;
        }
        // 有本机帧等发送位时，先保留它，跳过随后到来的本机帧。
        if pending_local_tx.is_none() {
            *pending_local_tx = local.lock().await.on_frame(&frame);
        }
    }
}

async fn wait_heartbeat(deadline: Option<Instant>) {
    let Some(deadline) = deadline else {
        pending().await
    };
    if Instant::now() < deadline {
        Timer::at(deadline).await;
    }
}

pub(super) fn send_timed_frame(
    link: &CanLink,
    cob_id: u16,
    data: &[u8],
    deadline: Instant,
) -> Result<(), CanopenError> {
    let frame = Frame::new_standard(cob_id, data).expect("valid CANopen frame");
    link.try_send_until(frame, deadline)
        .map_err(|_| CanopenError::TxQueueFull)
}
