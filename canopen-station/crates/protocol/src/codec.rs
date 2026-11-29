//! PDO 载荷的位提取与 CiA 301 类型解码。
//!
//! 位提取把整帧载荷按小端打包成 u64，再 `(packed >> offset) & mask(width)`。
//! 这套语义在真机上验证过，不要改成"按字节对齐取值"之类看起来更自然的写法。
//!
//! 类型解码交给 `canopen-rs` 的 `Value::decode_le`——这样上位机解码和下位机编码
//! 用的是同一份实现，字节序和类型解释不可能漂移。

pub use canopen_rs::datatypes::{DataType, Value};

/// 经典 CAN 一帧最多 8 字节，打包进 u64 正好。CAN FD 不适用（本项目只用经典帧）。
pub const MAX_CLASSIC_PAYLOAD: usize = 8;

/// 从载荷里按位偏移和位宽抠出原始位模式。
///
/// 支持跨字节、非字节对齐的偏移（例如 offset=12, width=8），
/// 这是 PDO 映射的常态，不能假设字段都字节对齐。
///
/// 返回 `None` 的情况：位宽为 0 或超过 64、偏移越界、载荷超过 8 字节。
pub fn extract_field(payload: &[u8], offset_bits: u32, width_bits: u32) -> Option<u64> {
    if width_bits == 0 || width_bits > 64 || payload.len() > MAX_CLASSIC_PAYLOAD {
        return None;
    }
    let total_bits = (payload.len() * 8) as u32;
    if offset_bits >= total_bits || width_bits > total_bits - offset_bits {
        return None;
    }
    let mut packed: u64 = 0;
    for (i, byte) in payload.iter().enumerate() {
        packed |= u64::from(*byte) << (i * 8);
    }
    let mask = if width_bits >= 64 {
        u64::MAX
    } else {
        (1u64 << width_bits) - 1
    };
    Some((packed >> offset_bits) & mask)
}

/// 把若干字段值按 (offset, width) 打包回一帧，用于发送 RPDO。
///
/// 与 `extract_field` 互逆。任何一项越界或值超出位宽能表示的范围都返回 `None`，
/// 不做静默截断——发出去一帧错的 RPDO 比不发危险得多。
pub fn pack_fields(fields: &[(u32, u32)], values: &[u64], total_bytes: usize) -> Option<Vec<u8>> {
    if fields.len() != values.len() || total_bytes == 0 || total_bytes > MAX_CLASSIC_PAYLOAD {
        return None;
    }
    let total_bits = (total_bytes * 8) as u32;
    let mut packed: u64 = 0;
    for (&(offset, width), &value) in fields.iter().zip(values) {
        if width == 0 || width > 64 || offset >= total_bits || width > total_bits - offset {
            return None;
        }
        let mask = if width >= 64 {
            u64::MAX
        } else {
            (1u64 << width) - 1
        };
        if value > mask {
            return None;
        }
        packed |= (value & mask) << offset;
    }
    Some(packed.to_le_bytes()[..total_bytes].to_vec())
}

/// 把抠出来的原始位模式按 CANopen 类型解成 f64。
///
/// `width_bits` 必须与该类型的固定长度一致，否则返回 `None`——
/// 目的是让"类型标错了"暴露成缺数据，而不是悄悄给出一个错误的数值。
pub fn decode_field(data_type: DataType, raw: u64, width_bits: u32) -> Option<f64> {
    let expected = data_type.fixed_size()?;
    let bytes = usize::try_from((width_bits + 7) / 8).ok()?;
    if bytes != expected {
        return None;
    }
    let mut buf = [0u8; MAX_CLASSIC_PAYLOAD];
    buf[..bytes].copy_from_slice(&raw.to_le_bytes()[..bytes]);
    let value = Value::decode_le(data_type, &buf[..bytes]).ok()?;
    value_to_f64(&value)
}

/// `Value` → f64。布尔按 0/1 处理，变长类型（字符串/OCTET_STRING/DOMAIN）不适用。
pub fn value_to_f64(value: &Value) -> Option<f64> {
    Some(match *value {
        Value::Boolean(b) => {
            if b {
                1.0
            } else {
                0.0
            }
        }
        Value::Integer8(v) => f64::from(v),
        Value::Integer16(v) => f64::from(v),
        Value::Integer32(v) => f64::from(v),
        Value::Integer64(v) => v as f64,
        Value::Unsigned8(v) => f64::from(v),
        Value::Unsigned16(v) => f64::from(v),
        Value::Unsigned32(v) => f64::from(v),
        Value::Unsigned64(v) => v as f64,
        Value::Real32(v) => f64::from(v),
        Value::Real64(v) => v,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_little_endian_fields() {
        // 载荷 = 100.0f32 (00 00 C8 42) ++ 0.2f32 (CD CC 4C 3E)
        let payload = [0x00, 0x00, 0xC8, 0x42, 0xCD, 0xCC, 0x4C, 0x3E];
        let lane0 = extract_field(&payload, 0, 32).unwrap();
        let lane1 = extract_field(&payload, 32, 32).unwrap();
        assert_eq!(lane0, 0x42C8_0000);
        assert_eq!(lane1, 0x3E4C_CCCD);

        let v0 = decode_field(DataType::Real32, lane0, 32).unwrap();
        let v1 = decode_field(DataType::Real32, lane1, 32).unwrap();
        assert!((v0 - 100.0).abs() < 1e-4, "lane0 = {v0}");
        assert!((v1 - 0.2).abs() < 1e-6, "lane1 = {v1}");
    }

    #[test]
    fn extracts_unaligned_cross_byte_field() {
        // 小端打包：[0x5F, 0xF0] → packed = 0xF05F
        //   byte0 = 0x5F = 0101_1111  → bit0..bit7
        //   byte1 = 0xF0 = 1111_0000  → bit8..bit15
        // 从 bit4 取 8 位横跨两个字节：低 4 位来自 byte0 的高半 (0101 → 0x5)，
        // 高 4 位来自 byte1 的低半 (0000 → 0x0)，合成 0x05。
        let payload = [0x5F, 0xF0];
        assert_eq!(extract_field(&payload, 4, 8), Some(0x05));
        assert_eq!(extract_field(&payload, 0, 4), Some(0xF)); // byte0 低半
        assert_eq!(extract_field(&payload, 12, 4), Some(0xF)); // byte1 高半
        assert_eq!(extract_field(&payload, 8, 8), Some(0xF0)); // 整个 byte1
    }

    #[test]
    fn rejects_out_of_range_requests() {
        assert_eq!(extract_field(&[0x01, 0x02], 0, 0), None);
        assert_eq!(extract_field(&[0x01, 0x02], 16, 8), None); // 偏移越过载荷
        assert_eq!(extract_field(&[0x01, 0x02], 12, 8), None); // 宽度越界
        assert_eq!(extract_field(&[0u8; 9], 0, 8), None); // 超过经典 CAN 8 字节
    }

    #[test]
    fn signed_types_decode_negative() {
        // -2i32 = 0xFFFFFFFE
        let raw = extract_field(&[0xFE, 0xFF, 0xFF, 0xFF], 0, 32).unwrap();
        assert_eq!(decode_field(DataType::Integer32, raw, 32), Some(-2.0));
        // -125i8 = 0x83
        let raw8 = extract_field(&[0x83], 0, 8).unwrap();
        assert_eq!(decode_field(DataType::Integer8, raw8, 8), Some(-125.0));
    }

    #[test]
    fn width_must_match_declared_type() {
        // 声明 REAL32 却只给 16 位：必须报 None，不能悄悄给个错值。
        assert_eq!(decode_field(DataType::Real32, 0x42C8, 16), None);
        // 声明 UNSIGNED8 却给 32 位：同样拒绝。
        assert_eq!(decode_field(DataType::Unsigned8, 0x42C8_0000, 32), None);
        assert_eq!(decode_field(DataType::Unsigned8, 0xFF, 8), Some(255.0));
    }

    #[test]
    fn boolean_maps_to_zero_one() {
        assert_eq!(decode_field(DataType::Boolean, 1, 8), Some(1.0));
        assert_eq!(decode_field(DataType::Boolean, 0, 8), Some(0.0));
    }

    #[test]
    fn pack_is_inverse_of_extract() {
        let fields = [(0u32, 32u32), (32, 16), (48, 8)];
        let values = [0x42C8_0000u64, 0xBEEF, 0x7A];
        let frame = pack_fields(&fields, &values, 8).unwrap();
        assert_eq!(frame.len(), 8);
        for (&(offset, width), &expected) in fields.iter().zip(&values) {
            assert_eq!(extract_field(&frame, offset, width), Some(expected));
        }
    }

    #[test]
    fn pack_rejects_value_exceeding_width() {
        // 8 位装不下 0x1FF；静默截断会发出一帧设备读不懂的 RPDO。
        assert_eq!(pack_fields(&[(0, 8)], &[0x1FF], 8), None);
        assert_eq!(pack_fields(&[(0, 8)], &[0xFF], 8).unwrap()[0], 0xFF);
    }
}
