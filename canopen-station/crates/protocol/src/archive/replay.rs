use std::{
    fs::File,
    io::{self, BufReader},
    path::Path,
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::DerivedOperation;

// Distinguish an unchanged channel from an update that produced no valid value.
// Readers unaware of formulas see both as an empty cell.
pub const UNCHANGED: f64 = f64::from_bits(0x7ff8_0000_0000_0001);
pub const INVALID: f64 = f64::from_bits(0x7ff8_0000_0000_0002);

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(untagged)]
pub enum SampleOperand {
    Slot(usize),
    Constant { constant: f64 },
}

impl SampleOperand {
    pub fn slot(self) -> Option<usize> {
        match self {
            Self::Slot(slot) => Some(slot),
            Self::Constant { .. } => None,
        }
    }

    fn read(
        self,
        lookup: impl Fn(usize) -> Option<(f64, Duration)>,
    ) -> Option<(f64, Option<Duration>)> {
        match self {
            Self::Slot(slot) => lookup(slot).map(|(value, age)| (value, Some(age))),
            Self::Constant { constant } => Some((constant, None)),
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Calculation {
    pub left: SampleOperand,
    pub right: SampleOperand,
    pub operation: DerivedOperation,
    pub max_skew_ms: u32,
    pub scale: f64,
    pub bias: f64,
}

impl Calculation {
    pub fn evaluate(
        self,
        timeout: Duration,
        lookup: impl Fn(usize) -> Option<(f64, Duration)>,
    ) -> Option<(f64, Duration)> {
        let (left, left_age) = self.left.read(&lookup)?;
        let (right, right_age) = self.right.read(lookup)?;
        let oldest = left_age.max(right_age)?;
        if oldest >= timeout
            || left_age.zip(right_age).is_some_and(|(left, right)| {
                left.abs_diff(right) > Duration::from_millis(u64::from(self.max_skew_ms))
            })
        {
            return None;
        }
        let value = match self.operation {
            DerivedOperation::Add => left + right,
            DerivedOperation::Subtract => left - right,
            DerivedOperation::Multiply => left * right,
            DerivedOperation::Divide if right == 0.0 => return None,
            DerivedOperation::Divide => left / right,
            DerivedOperation::AbsoluteDifference => (left - right).abs(),
        } * self.scale
            + self.bias;
        value.is_finite().then_some((value, oldest))
    }

    pub fn slots(self) -> impl Iterator<Item = usize> {
        [self.left.slot(), self.right.slot()].into_iter().flatten()
    }
}

#[derive(Deserialize, Serialize)]
pub struct DerivedColumn {
    pub position: usize,
    pub key: String,
    #[serde(flatten)]
    pub calculation: Calculation,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayMetadata {
    pub stale_ms: u64,
    pub derived: Vec<DerivedColumn>,
}

#[derive(Deserialize, Serialize)]
pub struct Metadata {
    #[serde(default)]
    pub project: String,
    pub columns: Vec<String>,
    #[serde(default, rename = "staleMs", skip_serializing_if = "Option::is_none")]
    pub stale_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<ReplayMetadata>,
}

impl Metadata {
    pub fn read(path: &Path) -> io::Result<Option<Self>> {
        let path = path.with_extension("json");
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "无效的归档元数据文件",
            ));
        }
        Ok(Some(serde_json::from_reader(BufReader::new(File::open(
            path,
        )?))?))
    }

    pub fn unnamed(project: String, count: usize) -> Self {
        Self {
            project,
            columns: (1..=count)
                .map(|index| format!("channel_{index}"))
                .collect(),
            stale_ms: None,
            replay: None,
        }
    }
}

pub struct Replay {
    pub columns: Vec<String>,
    derived: Vec<DerivedColumn>,
    timeout: Duration,
    last: Vec<Option<(f64, Duration)>>,
    expiries: Vec<Option<Duration>>,
}

impl Replay {
    pub fn new(metadata: Metadata, count: usize) -> io::Result<Self> {
        if metadata.columns.len() != count {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "归档列数与元数据不一致",
            ));
        }
        let mut columns = metadata.columns;
        let mut derived = Vec::new();
        let mut timeout = Duration::from_millis(metadata.stale_ms.unwrap_or(0));
        if let Some(replay) = metadata.replay {
            derived = replay.derived;
            derived.sort_unstable_by_key(|column| column.position);
            timeout = Duration::from_millis(replay.stale_ms);
            let total = count + derived.len();
            if timeout.is_zero()
                || total > super::MAX_CHANNELS as usize
                || derived
                    .windows(2)
                    .any(|pair| pair[0].position == pair[1].position)
                || derived.iter().any(|column| {
                    column.position >= total
                        || column.calculation.slots().next().is_none()
                        || column.calculation.slots().any(|slot| slot >= count)
                })
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "无效的归档派生列配置",
                ));
            }
            for column in &derived {
                columns.insert(column.position, column.key.clone());
            }
        }
        let expiries = vec![None; columns.len()];
        Ok(Self {
            columns,
            derived,
            timeout,
            last: vec![None; count],
            expiries,
        })
    }

    pub fn lookback_secs(&self) -> f64 {
        if self.derived.is_empty() {
            0.0
        } else {
            self.timeout.as_secs_f64()
        }
    }

    pub fn reset(&mut self) {
        self.last.fill(None);
        self.expiries.fill(None);
    }

    /// Expiry of the most recent finite value. Formulas age from their oldest input.
    pub fn expiry(&self, column: usize, time: f64) -> Option<f64> {
        self.expiries[column]
            .map(|expiry| expiry.as_secs_f64())
            .or_else(|| (!self.timeout.is_zero()).then(|| time + self.timeout.as_secs_f64()))
    }

    pub fn expand(&mut self, time: f64, values: Vec<f64>) -> io::Result<Vec<f64>> {
        if self.derived.is_empty() {
            return Ok(values);
        }
        let now = Duration::try_from_secs_f64(time)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let updated = |value: f64| value.to_bits() != UNCHANGED.to_bits();
        for (last, value) in self.last.iter_mut().zip(values.iter().copied()) {
            if updated(value) {
                *last = value.is_finite().then_some((value, now));
            }
        }
        let mut output = Vec::with_capacity(self.columns.len());
        let mut physical = values.iter().copied();
        for column in &self.derived {
            output.extend(physical.by_ref().take(column.position - output.len()));
            if column.calculation.slots().any(|slot| updated(values[slot])) {
                let sample = column.calculation.evaluate(self.timeout, |slot| {
                    let (value, at) = self.last[slot]?;
                    Some((value, now.checked_sub(at)?))
                });
                self.expiries[column.position] =
                    sample.and_then(|(_, age)| now.checked_add(self.timeout - age));
                output.push(sample.map_or(INVALID, |(value, _)| value));
            } else {
                output.push(UNCHANGED);
            }
        }
        output.extend(physical);
        Ok(output)
    }
}
