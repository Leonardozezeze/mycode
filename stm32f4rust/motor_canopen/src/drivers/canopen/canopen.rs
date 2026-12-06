//! CANopen 服务入口，负责启动任务、发送 NMT 和分流接收帧。

use canopen_rs::{NmtCommand, NodeId, nmt};
use core::future::pending;
use embassy_executor::Spawner;
use embassy_futures::select::{Either4, select4};
use embassy_stm32::can::{CanRx, Frame, enums::BusError, frame::Envelope};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Duration, Instant};

use super::{
    FastSdo, Sdo, canopen_od::object_dictionary, config::CANOPEN_NMT_TX_TIMEOUT_MS,
    local_node::LocalNode, sdo_transport::SdoTransport, tasks,
};
use crate::comm::quality::QualitySample;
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
    quality_sample: Signal<CriticalSectionRawMutex, QualitySample>,
    actuator_distance: Signal<CriticalSectionRawMutex, f32>,
}

impl Canopen {
    pub(crate) const fn new(link: &'static CanLink) -> Self {
        Self {
            link,
            sdo_transport: SdoTransport::new(link),
            quality_sample: Signal::new(),
            actuator_distance: Signal::new(),
        }
    }

    pub(crate) fn spawn(&'static self, spawner: Spawner, rx: CanRx<'static>) {
        spawner
            .spawn(tasks::canopen_task(rx, self))
            .expect("failed to spawn CANopen task");
    }

    pub(crate) fn f_sdo(&self) -> FastSdo<'_> {
        FastSdo::new(&self.sdo_transport)
    }

    pub(crate) fn sdo(&self) -> Sdo<'_> {
        Sdo::new(&self.sdo_transport)
    }

    pub(crate) async fn wait_quality_sample(&self) -> QualitySample {
        self.quality_sample.wait().await
    }

    pub(crate) fn update_actuator_distance(&self, distance_mm: f32) {
        self.actuator_distance.signal(distance_mm);
    }

    /// 将 NMT Start 帧放入发送队列。
    pub(crate) fn start_node(&self, node: NodeId) -> Result<(), CanopenError> {
        let data = nmt::encode_command(NmtCommand::StartRemoteNode, node);
        let deadline = Instant::now() + Duration::from_millis(CANOPEN_NMT_TX_TIMEOUT_MS);
        send_timed_frame(self.link, nmt::NMT_COMMAND_COB_ID, &data, deadline)
    }

    pub(super) async fn run(&self, mut rx: CanRx<'_>) -> ! {
        let mut local = LocalNode::new(object_dictionary);
        let mut pending_local_tx = Some(local.boot());

        loop {
            match select4(
                self.queue_local_frame(pending_local_tx),
                local.wait_heartbeat(),
                rx.read(),
                self.actuator_distance.wait(),
            )
            .await
            {
                Either4::First(()) => pending_local_tx = None,
                Either4::Second(()) => {
                    let _ = self.link.try_send(local.heartbeat());
                }
                Either4::Third(event) => {
                    self.dispatch_receive(event, &mut local, &mut pending_local_tx)
                }
                Either4::Fourth(distance_mm) => {
                    if let Some(frame) = local.set_actuator_distance(distance_mm) {
                        self.link.send(frame).await;
                    }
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

    fn dispatch_receive<const N: usize>(
        &self,
        event: Result<Envelope, BusError>,
        local: &mut LocalNode<N>,
        pending_local_tx: &mut Option<Frame>,
    ) {
        let frame = match event {
            Ok(envelope) => envelope.frame,
            Err(error) => {
                self.link.record_bus_error(&error);
                return;
            }
        };
        if let Some(sample) = QualitySample::from_frame(&frame) {
            self.quality_sample.signal(sample);
            return;
        }
        if self.sdo_transport.on_response(&frame) {
            return;
        }
        // 有本机帧等发送位时，先保留它，跳过随后到来的本机帧。
        if pending_local_tx.is_none() {
            *pending_local_tx = local.on_frame(&frame);
        }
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
