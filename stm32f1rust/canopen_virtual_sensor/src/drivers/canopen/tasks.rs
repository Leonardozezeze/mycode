//! CANopen 的 Embassy 任务入口。

use embassy_stm32::can::CanRx;
use embassy_time::{Instant, Timer};

use super::{Canopen, local_node::SharedLocalNode};
use crate::drivers::can::CanLink;

#[embassy_executor::task]
pub(super) async fn canopen_task(
    rx: CanRx<'static>,
    canopen: &'static Canopen,
    local: &'static SharedLocalNode,
) {
    canopen.run(rx, local).await;
}

#[embassy_executor::task]
pub(super) async fn tpdo_task(local: &'static SharedLocalNode, link: &'static CanLink) {
    let period = local.lock().await.sensor_period();
    let mut next_sample = Instant::now() + period;

    loop {
        Timer::at(next_sample).await;
        next_sample += period;
        let now = Instant::now();
        if next_sample <= now {
            next_sample = now + period;
        }
        let frame = local.lock().await.sample_sensor();
        if let Some(frame) = frame {
            // 发送队列满时丢弃，已入队的样本只在下一次采样前有效。
            let _ = link.try_send_until(frame, next_sample);
        }
    }
}
