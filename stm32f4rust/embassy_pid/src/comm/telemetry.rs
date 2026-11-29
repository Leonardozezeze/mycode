//! 自动模式、品质数据、电机转速和推杆行程的 CAN 协议。

/// 自动模式的 CAN 标准帧 ID。单字节有效载荷为 0（关闭）或 1（开启）。
pub const CAN_AUTOMODE_FRAME_ID: u16 = 0x099;
/// 品质数据的 CAN 标准帧 ID。
pub const CAN_QUALITY_FRAME_ID: u16 = 0x100;
/// 电机转速的 CAN 标准帧 ID。
pub const CAN_SPEED_FRAME_ID: u16 = 0x101;
/// 推杆行程的 CAN 标准帧 ID。
pub const CAN_ACTUATOR_FRAME_ID: u16 = 0x102;

const ACTUATOR_STOPPED: u8 = 1;

#[derive(Clone, Copy)]
pub struct QualitySample {
    pub impurity_ratio: f32,
    pub broken_ratio: f32,
}

/// 前四字节为含杂率，后四字节为破碎率。字段均为 0～1 的小端 f32。
pub fn decode_quality_payload(payload: &[u8]) -> Option<QualitySample> {
    let payload: &[u8; 8] = payload.try_into().ok()?;
    let (impurity, broken) = payload.split_at(4);
    let impurity_ratio = f32::from_le_bytes(impurity.try_into().ok()?);
    let broken_ratio = f32::from_le_bytes(broken.try_into().ok()?);
    if !(0.0..=1.0).contains(&impurity_ratio) || !(0.0..=1.0).contains(&broken_ratio) {
        return None;
    }
    Some(QualitySample {
        impurity_ratio,
        broken_ratio,
    })
}

/// 两个转速均以 RPM 为单位，按实测、目标顺序编码为小端 f32。
pub fn encode_speed_payload(measured_rpm: f32, target_rpm: f32) -> [u8; 8] {
    let mut payload = [0; 8];
    payload[..4].copy_from_slice(&measured_rpm.to_le_bytes());
    payload[4..].copy_from_slice(&target_rpm.to_le_bytes());
    payload
}

/// 静止时的已知行程。前四字节为位置（mm）的小端 f32，第五字节为停止状态。
pub fn encode_actuator_payload(position_mm: f32) -> [u8; 5] {
    let mut payload = [0; 5];
    payload[..4].copy_from_slice(&position_mm.to_le_bytes());
    payload[4] = ACTUATOR_STOPPED;
    payload
}
