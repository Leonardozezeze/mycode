use crate::drivers::can::CanLink;
use embassy_futures::select::{Either, select};
use embassy_stm32::can::{CanRx, CanTx, Mailbox};

#[embassy_executor::task]
pub async fn can_tx_task(mut tx: CanTx<'static>, link: &'static CanLink) {
    loop {
        let transmit = async {
            let frame = link.tx_queue.receive().await;
            tx.write(&frame).await;
        };
        if let Either::First(()) = select(link.tx_reset_requested.wait(), transmit).await {
            link.tx_queue.clear();
            for mailbox in [Mailbox::Mailbox0, Mailbox::Mailbox1, Mailbox::Mailbox2] {
                tx.abort(mailbox);
            }
            link.tx_reset_done.signal(());
        }
    }
}
#[embassy_executor::task]
pub async fn can_rx_task(mut rx: CanRx<'static>, link: &'static CanLink) {
    loop {
        let event = rx.read().await;
        if let Err(error) = &event {
            link.record_bus_error(error);
        }
        // 接收队列满时丢弃当前事件，继续接收并统计总线错误。
        let _ = link.rx_queue.try_send(event);
    }
}
