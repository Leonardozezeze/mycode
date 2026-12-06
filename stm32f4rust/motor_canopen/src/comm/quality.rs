//! 外部质量传感节点的 TPDO1 信号解码。

use embassy_stm32::can::Frame;
use embedded_can::Id;

pub const QUALITY_NODE_ID: u8 = 0x10;
pub const QUALITY_TPDO1_COB_ID: u16 = 0x180 + QUALITY_NODE_ID as u16;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QualitySample {
    pub broken_rate: f32,
    pub impurity_rate: f32,
}

impl QualitySample {
    /// TPDO1 映射为两个 IEEE-754 REAL32，按 CANopen 小端字节序排列。
    pub fn from_tpdo1(data: &[u8]) -> Option<Self> {
        let payload: [u8; 8] = data.try_into().ok()?;
        let sample = Self {
            broken_rate: f32::from_le_bytes(payload[..4].try_into().ok()?),
            impurity_rate: f32::from_le_bytes(payload[4..].try_into().ok()?),
        };
        (sample.broken_rate.is_finite()
            && sample.impurity_rate.is_finite()
            && (0.0..=1.0).contains(&sample.broken_rate)
            && (0.0..=1.0).contains(&sample.impurity_rate))
        .then_some(sample)
    }

    pub fn from_frame(frame: &Frame) -> Option<Self> {
        match frame.id() {
            Id::Standard(id) if id.as_raw() == QUALITY_TPDO1_COB_ID => {}
            _ => return None,
        }
        if frame.header().rtr() || frame.header().len() != 8 {
            return None;
        }
        Self::from_tpdo1(frame.data())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_little_endian_float_pair() {
        let mut data = [0; 8];
        data[..4].copy_from_slice(&0.25_f32.to_le_bytes());
        data[4..].copy_from_slice(&0.035_f32.to_le_bytes());

        assert_eq!(
            QualitySample::from_tpdo1(&data),
            Some(QualitySample {
                broken_rate: 0.25,
                impurity_rate: 0.035,
            })
        );
    }

    #[test]
    fn rejects_wrong_size_non_finite_and_out_of_range_values() {
        assert_eq!(QualitySample::from_tpdo1(&[0; 7]), None);
        for (broken, impurity) in [
            (f32::NAN, 0.02),
            (0.2, f32::INFINITY),
            (-0.01, 0.02),
            (0.2, 1.01),
        ] {
            let mut data = [0; 8];
            data[..4].copy_from_slice(&broken.to_le_bytes());
            data[4..].copy_from_slice(&impurity.to_le_bytes());
            assert_eq!(QualitySample::from_tpdo1(&data), None);
        }
    }

    #[test]
    fn only_accepts_standard_tpdo1_from_node_10() {
        let payload = [0; 8];
        let correct = Frame::new_standard(QUALITY_TPDO1_COB_ID, &payload).unwrap();
        let other_node = Frame::new_standard(0x191, &payload).unwrap();
        let extended = Frame::new_extended(QUALITY_TPDO1_COB_ID as u32, &payload).unwrap();

        assert_eq!(
            QualitySample::from_frame(&correct),
            Some(QualitySample {
                broken_rate: 0.0,
                impurity_rate: 0.0,
            })
        );
        assert_eq!(QualitySample::from_frame(&other_node), None);
        assert_eq!(QualitySample::from_frame(&extended), None);
    }
}
