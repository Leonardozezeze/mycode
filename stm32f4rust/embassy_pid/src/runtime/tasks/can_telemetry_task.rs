//! 周期上报电机转速、推杆行程和自动模式。

use super::{actuator_task, automatic, speed_control};
use crate::{
    comm::telemetry::{
        CAN_ACTUATOR_FRAME_ID, CAN_AUTOMODE_FRAME_ID, CAN_SPEED_FRAME_ID, encode_actuator_payload,
        encode_speed_payload,
    },
    drivers::can::CanLink,
    runtime::config::{automatic::UPDATE_PERIOD_MS, can::CAN_TELEMETRY_PERIOD_MS},
};
use embassy_stm32::can::Frame;
use embassy_sync::channel::TrySendError;
use embassy_time::{Duration, Instant, Timer};

/// 将一帧转速遥测非阻塞地放入 CAN 发送队列。
pub(in crate::runtime) fn try_send_speed(
    link: &CanLink,
    measured_rpm: f32,
    target_rpm: f32,
) -> Result<(), TrySendError<Frame>> {
    let payload = encode_speed_payload(measured_rpm, target_rpm);
    let frame = Frame::new_standard(CAN_SPEED_FRAME_ID, &payload)
        .expect("invalid CAN speed telemetry frame");
    link.try_send(frame)
}

#[embassy_executor::task]
pub async fn can_telemetry_task(link: &'static CanLink) {
    let period = Duration::from_millis(CAN_TELEMETRY_PERIOD_MS);
    let automode_period = Duration::from_millis(UPDATE_PERIOD_MS);
    let mut automode_deadline = Instant::now();
    let mut deadline = automode_deadline + period;

    loop {
        Timer::at(deadline).await;
        // 从本次唤醒重新计时，错过的周期不补发。
        let now = Instant::now();
        deadline = now + period;
        let speed = speed_control::status();
        // 队列满时跳过本帧，CanLink 会记录队列满次数。
        let _ = try_send_speed(link, speed.rpm, speed.target_rpm);

        let actuator = actuator_task::status();
        if !actuator.busy
            && let Some(position_mm) = actuator.position_mm
        {
            let payload = encode_actuator_payload(position_mm);
            let frame = Frame::new_standard(CAN_ACTUATOR_FRAME_ID, &payload)
                .expect("invalid CAN actuator telemetry frame");
            let _ = link.try_send(frame);
        }

        if now >= automode_deadline {
            automode_deadline = now + automode_period;
            let payload = [u8::from(automatic::is_enabled())];
            let frame = Frame::new_standard(CAN_AUTOMODE_FRAME_ID, &payload)
                .expect("invalid CAN automode telemetry frame");
            let _ = link.try_send(frame);
        }
    }
}
