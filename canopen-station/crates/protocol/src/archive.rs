//! SWAVE001 会话格式（v3）：固定 24 字节头 + 可变列数的定长样本。
use std::io::{self, Read, Seek, SeekFrom, Write};

mod replay;
pub use replay::{
    Calculation, DerivedColumn, Metadata, Replay, ReplayMetadata, SampleOperand, INVALID, UNCHANGED,
};

const MAGIC: &[u8; 8] = b"SWAVE001";
const MAX_CHANNELS: u32 = 4096;

#[derive(Debug, Clone, Copy)]
pub struct Header {
    pub version: u32,
    pub channels: u32,
    pub started_ms: i64,
}

impl Header {
    pub fn read(input: &mut impl Read) -> io::Result<Self> {
        let mut bytes = [0; 24];
        input.read_exact(&mut bytes)?;
        let version = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let channels = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
        if &bytes[..8] != MAGIC || version != 3 || !(1..=MAX_CHANNELS).contains(&channels) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "不支持的会话格式",
            ));
        }
        Ok(Self {
            version,
            channels,
            started_ms: i64::from_le_bytes(bytes[16..24].try_into().unwrap()),
        })
    }

    pub fn write_v3(out: &mut impl Write, channels: usize, started_ms: i64) -> io::Result<()> {
        if !(1..=MAX_CHANNELS as usize).contains(&channels) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "归档列数超出范围",
            ));
        }
        out.write_all(MAGIC)?;
        out.write_all(&3u32.to_le_bytes())?;
        out.write_all(&(channels as u32).to_le_bytes())?;
        out.write_all(&started_ms.to_le_bytes())
    }
}

pub fn write_sample(out: &mut impl Write, elapsed: f64, values: &[f64]) -> io::Result<()> {
    out.write_all(&elapsed.to_le_bytes())?;
    for value in values {
        out.write_all(&value.to_le_bytes())?;
    }
    Ok(())
}

/// 通过定长记录读取完整样本。断电留下的部分记录在文件末尾忽略。
pub struct Samples<R> {
    input: R,
    bytes: Vec<u8>,
    pub header: Header,
}

impl<R: Read> Samples<R> {
    pub fn open(mut input: R) -> io::Result<Self> {
        let header = Header::read(&mut input)?;
        Ok(Self {
            input,
            header,
            bytes: vec![0; (1 + header.channels as usize) * 8],
        })
    }

    pub fn next_sample(&mut self) -> io::Result<Option<(f64, Vec<f64>)>> {
        match self.input.read_exact(&mut self.bytes) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(error),
        }
        let mut columns = self
            .bytes
            .chunks_exact(8)
            .map(|bytes| f64::from_le_bytes(bytes.try_into().unwrap()));
        let time = columns.next().unwrap();
        if !time.is_finite() || time < 0.0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "无效的采样时间"));
        }
        Ok(Some((time, columns.collect())))
    }
}

impl<R: Read + Seek> Samples<R> {
    pub fn seek_sample(&mut self, index: u64) -> io::Result<()> {
        let offset = index
            .checked_mul(self.bytes.len() as u64)
            .and_then(|value| value.checked_add(24))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "归档偏移越界"))?;
        self.input.seek(SeekFrom::Start(offset))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_samples_in_little_endian_order() {
        let mut bytes = Vec::new();
        Header::write_v3(&mut bytes, 2, 123).unwrap();
        write_sample(&mut bytes, 0.25, &[1.0, 2.0]).unwrap();
        let mut reader = Samples::open(bytes.as_slice()).unwrap();
        assert_eq!(reader.header.started_ms, 123);
        let (time, values) = reader.next_sample().unwrap().unwrap();
        assert_eq!(time, 0.25);
        assert_eq!(values, vec![1.0, 2.0]);
    }

    #[test]
    fn rejects_unsupported_versions() {
        for version in [1u32, 2, 4] {
            let mut bytes = b"SWAVE001".to_vec();
            bytes.extend(version.to_le_bytes());
            bytes.extend(4u32.to_le_bytes());
            bytes.extend(0i64.to_le_bytes());
            assert!(Samples::open(bytes.as_slice()).is_err());
        }
    }

    #[test]
    fn reads_dynamic_columns_and_ignores_partial_tail() {
        let mut bytes = Vec::new();
        Header::write_v3(&mut bytes, 2, 123).unwrap();
        write_sample(&mut bytes, 1.2, &[25.0, f64::NAN]).unwrap();
        bytes.extend(2.0f64.to_le_bytes());
        let mut reader = Samples::open(bytes.as_slice()).unwrap();
        let (time, values) = reader.next_sample().unwrap().unwrap();
        assert_eq!(time, 1.2);
        assert_eq!(values[0], 25.0);
        assert!(values[1].is_nan());
        assert!(reader.next_sample().unwrap().is_none());
    }
}
