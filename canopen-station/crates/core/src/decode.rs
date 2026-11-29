//! 演示模式解码：没有工程配置时，把一个 COB-ID 的载荷按小端 f32 拆成固定几路。
//!
//! 这是给 `vcan0` 联调和首次开机用的最小链路，不参与正式采集；
//! 加载工程 JSON 后由 `station-protocol` 的信号定义决定解码方式
//! （对象地址、位偏移、位宽、CANopen 数据类型、scale/bias）。

/// 拆出的通道数。经典 CAN 一帧最多 8 字节，按 4 字节一路正好两路。
pub const LANE_COUNT: usize = 2;

/// 把载荷按小端 f32 拆成 `LANE_COUNT` 路。
///
/// 载荷不足时缺失的路填 NaN——调用方会跳过 NaN，前端画成断线，
/// 不会把「没有数据」误当成 0。
pub fn f32_lanes(payload: &[u8]) -> [f32; LANE_COUNT] {
    let mut lanes = [f32::NAN; LANE_COUNT];
    for (lane, chunk) in payload.chunks_exact(4).take(LANE_COUNT).enumerate() {
        lanes[lane] = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
    lanes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 小端_f32_解码() {
        // 100.0f32 = 0x42C80000，小端字节序为 00 00 C8 42
        let payload = [0x00, 0x00, 0xC8, 0x42, 0xCD, 0xCC, 0x4C, 0x3E];
        let lanes = f32_lanes(&payload);
        assert!((lanes[0] - 100.0).abs() < 1e-6, "lane0 = {}", lanes[0]);
        // 0x3E4CCCCD = 0.2f32；旧协议里含杂率 0.2 表示 20%
        assert!((lanes[1] - 0.2).abs() < 1e-6, "lane1 = {}", lanes[1]);
    }

    #[test]
    fn 载荷不足时补_nan_而不是零() {
        let lanes = f32_lanes(&[0x00, 0x00, 0xC8, 0x42]);
        assert!((lanes[0] - 100.0).abs() < 1e-6);
        assert!(lanes[1].is_nan(), "缺失的路必须是 NaN，否则会被画成 0");
    }

    #[test]
    fn 空载荷全部_nan() {
        for lane in f32_lanes(&[]) {
            assert!(lane.is_nan());
        }
    }
}
