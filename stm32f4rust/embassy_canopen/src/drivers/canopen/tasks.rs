//! CANopen 的 Embassy 任务入口。

use embassy_stm32::can::CanRx;

use super::Canopen;

#[embassy_executor::task]
pub(super) async fn canopen_task(rx: CanRx<'static>, canopen: &'static Canopen) {
    canopen.run(rx).await;
}
