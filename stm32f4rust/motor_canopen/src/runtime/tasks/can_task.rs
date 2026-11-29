use crate::drivers::can::CanLink;
use embassy_stm32::can::CanTx;
use embassy_time::{Instant, with_deadline};

#[embassy_executor::task]
pub async fn can_tx_task(mut tx: CanTx<'static>, link: &'static CanLink) {
    loop {
        let request = link.tx_queue.receive().await;
        let Some(deadline) = request.deadline else {
            tx.write(&request.frame).await;
            continue;
        };
        // 跳过在软件队列中已过期的帧，邮箱中的帧超时后尝试取消。
        if deadline <= Instant::now() {
            continue;
        }
        if let Ok(status) = with_deadline(deadline, tx.write(&request.frame)).await
            && with_deadline(deadline, tx.flush(status.mailbox()))
                .await
                .is_err()
        {
            tx.abort(status.mailbox());
        }
    }
}
