use super::automatic;
use crate::{
    comm::telemetry::{CAN_QUALITY_FRAME_ID, decode_quality_payload},
    drivers::can::CanLink,
};
use embassy_stm32::can::{CanRx, CanTx, Id};
#[embassy_executor::task]
pub async fn can_tx_task(mut tx: CanTx<'static>, link: &'static CanLink) {
    loop {
        let frame = link.tx_queue.receive().await;
        tx.write(&frame).await;
    }
}
#[embassy_executor::task]
pub async fn can_rx_task(mut rx: CanRx<'static>, link: &'static CanLink) {
    loop {
        let event = rx.read().await;
        match &event {
            Ok(envelope) if matches!(envelope.frame.id(), Id::Standard(id) if id.as_raw() == CAN_QUALITY_FRAME_ID) =>
            {
                let frame = &envelope.frame;
                if !frame.header().rtr()
                    && let Some(quality) = decode_quality_payload(frame.data())
                {
                    automatic::receive_quality(quality, envelope.ts);
                }
                continue;
            }
            Err(error) => link.record_bus_error(error),
            _ => {}
        }
        link.rx_queue.send(event).await;
    }
}
