use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Result};
use station_protocol::codec::{decode_field, extract_field, DataType};
use station_protocol::{
    archive::{Calculation, SampleOperand, INVALID, UNCHANGED},
    DerivedOperand, DerivedSignal, ProjectConfig, SignalDefinition, SignalSource,
};

struct Field {
    slot: usize,
    offset: u32,
    width: u32,
    data_type: DataType,
    scale: f64,
    bias: f64,
}

#[derive(Clone, Copy)]
struct DerivedField {
    slot: usize,
    calculation: Calculation,
}

#[derive(Default)]
pub struct FramePlan {
    fields: Vec<Field>,
    derived: Vec<DerivedField>,
}

#[derive(Clone, Default)]
pub struct Channel {
    sample: Option<(f64, Instant)>,
    last_valid_ms: Option<u64>,
    count: u64,
    mean: f64,
    min: f64,
    max: f64,
}

impl Channel {
    pub fn update(&mut self, value: Option<f64>, time: (Instant, u64)) {
        self.sample = value.filter(|v| v.is_finite()).map(|value| (value, time.0));
        if let Some((value, _)) = self.sample {
            self.last_valid_ms = Some(time.1);
            self.count += 1;
            if self.count == 1 {
                self.min = value;
                self.max = value;
            }
            self.min = self.min.min(value);
            self.max = self.max.max(value);
            self.mean += (value - self.mean) / self.count as f64;
        }
    }

    pub fn current(&self, now: Instant, timeout: Duration) -> Option<f64> {
        self.fresh_sample(now, timeout).map(|(value, _)| value)
    }

    fn fresh_sample(&self, now: Instant, timeout: Duration) -> Option<(f64, Instant)> {
        self.sample
            .filter(|(_, at)| now.saturating_duration_since(*at) < timeout)
    }

    pub fn last_valid_ms(&self) -> Option<u64> {
        self.last_valid_ms
    }

    pub fn aggregates(&self) -> [Option<f64>; 4] {
        if self.count == 0 {
            [None; 4]
        } else {
            [self.mean, self.min, self.max, self.max - self.min].map(|v| v.is_finite().then_some(v))
        }
    }
}

pub type Plan = HashMap<u32, FramePlan>;

pub fn compile_calculation(
    signal: &SignalDefinition,
    derived: &DerivedSignal,
    slot: impl Fn(&str) -> Option<usize>,
) -> Option<Calculation> {
    let operand = |operand: &DerivedOperand| match operand {
        DerivedOperand::Signal(id) => slot(id).map(SampleOperand::Slot),
        DerivedOperand::Constant { value, .. } => {
            Some(SampleOperand::Constant { constant: *value })
        }
    };
    Some(Calculation {
        left: operand(&derived.left)?,
        right: operand(&derived.right)?,
        operation: derived.operation,
        max_skew_ms: derived.max_skew_ms,
        scale: signal.scale,
        bias: signal.bias,
    })
}

pub fn compile(config: &ProjectConfig) -> Result<Plan> {
    config.validate().map_err(anyhow::Error::msg)?;
    for chart in &config.charts {
        if !chart.auto_y && chart.y_min >= chart.y_max {
            bail!("图表 {} 的 Y 轴上下限无效", chart.id);
        }
    }
    let mut plan = Plan::new();
    let mut inputs = HashMap::new();
    for (slot, signal) in config.signals.iter().enumerate() {
        if signal.source != SignalSource::CanopenTpdo {
            continue;
        }
        let address = signal.address;
        let data_type = DataType::from_index(signal.data_type)
            .ok_or_else(|| anyhow!("信号 {} 需要明确的 CANopen dataType", signal.id))?;
        if !(1..=127).contains(&address.node)
            || !(0..4).contains(&address.pdo)
            || address.bits == 0
            || address.offset.saturating_add(address.bits) > 64
            || !(data_type.fixed_size().map(|size| size as u32 * 8) == Some(address.bits)
                || (data_type == DataType::Boolean && address.bits == 1))
        {
            bail!("信号 {} 的节点、TPDO 编号、位段或类型无效", signal.id);
        }
        let cob_id = 0x180 + 0x100 * address.pdo as u32 + u32::from(address.node);
        inputs.insert(signal.id.as_str(), (slot, cob_id));
        plan.entry(cob_id).or_default().fields.push(Field {
            slot,
            offset: address.offset,
            width: address.bits,
            data_type,
            scale: signal.scale,
            bias: signal.bias,
        });
    }
    for (slot, signal) in config.signals.iter().enumerate() {
        let Some(derived) = &signal.derived else {
            continue;
        };
        let [left_cob, right_cob] = [&derived.left, &derived.right]
            .map(|operand| operand.signal_id().map(|id| inputs[id].1));
        let field = DerivedField {
            slot,
            calculation: compile_calculation(signal, derived, |id| Some(inputs[id].0))
                .expect("运算配置已校验"),
        };
        for cob in left_cob
            .into_iter()
            .chain(right_cob.filter(|&id| Some(id) != left_cob))
        {
            plan.entry(cob).or_default().derived.push(field);
        }
    }
    Ok(plan)
}

impl FramePlan {
    pub fn update(
        &self,
        payload: &[u8],
        channels: &mut [Channel],
        time: (Instant, u64),
        timeout: Duration,
    ) {
        for field in &self.fields {
            let value = extract_field(payload, field.offset, field.width)
                .and_then(|raw| decode_field(field.data_type, raw, field.width))
                .map(|value| value * field.scale + field.bias);
            channels[field.slot].update(value, time);
        }
        for field in &self.derived {
            let sample = field.calculation.evaluate(timeout, |slot| {
                let (value, at) = channels[slot].sample?;
                Some((value, time.0.saturating_duration_since(at)))
            });
            let (value, age) = sample.unzip();
            // A new sample from one input must not extend the other input's lifetime.
            channels[field.slot].update(value, (time.0 - age.unwrap_or_default(), time.1));
        }
    }

    pub fn archive_values(
        &self,
        slots: &[usize],
        channels: &[Channel],
        now: Instant,
    ) -> Option<Vec<f64>> {
        let updated = |slot| {
            self.fields.iter().any(|field| field.slot == slot)
                || self.derived.iter().any(|field| field.slot == slot)
        };
        if !slots.iter().copied().any(updated) {
            return None;
        }
        Some(
            slots
                .iter()
                .map(|&slot| {
                    if updated(slot) {
                        channels[slot]
                            .current(now, Duration::MAX)
                            .unwrap_or(INVALID)
                    } else {
                        UNCHANGED
                    }
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_mapping_handles_short_frames_and_expiry_per_signal() {
        let config =
            ProjectConfig::from_json(include_str!("../../../templates/quality.json")).unwrap();
        let plan = compile(&config).unwrap();
        let frame = &plan[&0x190];
        let now = Instant::now();
        let timeout = Duration::from_secs(1);
        let mut channels = vec![Channel::default(); 2];
        let payload = [0.25f32.to_le_bytes(), 0.125f32.to_le_bytes()].concat();
        frame.update(&payload, &mut channels, (now, 123), timeout);
        assert_eq!(channels[0].current(now, timeout), Some(25.0));
        assert_eq!(channels[1].current(now, timeout), Some(12.5));
        frame.update(&payload[..4], &mut channels, (now, 124), timeout);
        assert_eq!(channels[1].current(now, timeout), None);
        assert_eq!(channels[1].last_valid_ms(), Some(123));
        assert_eq!(channels[1].aggregates()[0], Some(12.5));
        assert_eq!(channels[0].current(now + timeout, timeout), None);
    }

    #[test]
    fn feeder_has_separate_quality_speed_and_state_frames() {
        let mut config =
            ProjectConfig::from_json(include_str!("../../../templates/feeder-demo.json")).unwrap();
        let plan = compile(&config).unwrap();
        for id in [0x185, 0x285, 0x385] {
            assert!(plan.contains_key(&id));
        }
        config.signals[4].address.offset = 64;
        assert!(compile(&config).is_err());
    }

    #[test]
    fn derived_signals_use_both_new_scaled_values_from_the_same_frame() {
        let config = ProjectConfig::from_json(r#"{
            "format":1,
            "signals":[
                {"id":"error", "source":"derived", "derived":{"leftSignalId":"target", "rightSignalId":"actual", "operation":"subtract", "maxSkewMs":0}},
                {"id":"magnitude", "source":"derived", "derived":{"leftSignalId":"target", "rightSignalId":"actual", "operation":"absoluteDifference"}},
                {"id":"target", "unit":"rpm", "source":"canopenTpdo", "dataType":"0x0003", "scale":10, "address":{"node":16,"pdo":0,"index":"0x2000","bits":16}},
                {"id":"actual", "unit":"rpm", "source":"canopenTpdo", "dataType":"0x0003", "bias":5, "address":{"node":16,"pdo":0,"index":"0x2001","offset":16,"bits":16}}
            ]
        }"#).unwrap();
        let plan = compile(&config).unwrap();
        let frame = &plan[&0x190];
        let mut channels = vec![Channel::default(); 4];
        let now = Instant::now();
        let timeout = Duration::from_secs(1);
        for (tick, values) in [(0, [150i16, 1445i16]), (1, [140, 1495])] {
            let payload = values.map(i16::to_le_bytes).concat();
            frame.update(
                &payload,
                &mut channels,
                (now + Duration::from_millis(tick), tick),
                timeout,
            );
        }
        let later = now + Duration::from_millis(2);
        assert_eq!(channels[0].current(later, timeout), Some(-100.0));
        assert_eq!(channels[1].current(later, timeout), Some(100.0));
        assert_eq!(channels[0].count, 2);
        assert_eq!(
            channels[0].aggregates(),
            [Some(-25.0), Some(-100.0), Some(50.0), Some(150.0)]
        );
        frame.update(&150i16.to_le_bytes(), &mut channels, (later, 2), timeout);
        assert_eq!(channels[0].current(later, timeout), None);
        assert_eq!(channels[0].last_valid_ms(), Some(1));
    }

    #[test]
    fn arithmetic_results_reach_the_archive_and_division_recovers_after_zero() {
        let config = ProjectConfig::from_json(r#"{
            "format":1,
            "signals":[
                {"id":"left", "source":"canopenTpdo", "dataType":"0x0002", "unit":"V", "address":{"node":16,"pdo":0,"index":"0x2000","bits":8}},
                {"id":"right", "source":"canopenTpdo", "dataType":"0x0002", "unit":"V", "address":{"node":16,"pdo":0,"index":"0x2001","offset":8,"bits":8}},
                {"id":"current", "source":"canopenTpdo", "dataType":"0x0002", "unit":"A", "address":{"node":16,"pdo":0,"index":"0x2002","offset":16,"bits":8}},
                {"id":"sum", "unit":"V", "source":"derived", "derived":{"leftSignalId":"left", "rightSignalId":"right", "operation":"add"}},
                {"id":"power", "unit":"W", "source":"derived", "derived":{"leftSignalId":"left", "rightSignalId":"current", "operation":"multiply"}},
                {"id":"resistance", "unit":"Ω", "source":"derived", "derived":{"leftSignalId":"left", "rightSignalId":"current", "operation":"divide"}}
            ]
        }"#).unwrap();
        let plan = compile(&config).unwrap();
        let frame = &plan[&0x190];
        let mut channels = vec![Channel::default(); config.signals.len()];
        let start = Instant::now();
        let timeout = Duration::from_secs(1);
        for (tick, current, quotient) in [(0, 2i8, Some(3.0)), (1, 0, None), (2, -2, Some(-3.0))] {
            let now = start + Duration::from_millis(tick);
            frame.update(&[6, 4, current as u8], &mut channels, (now, tick), timeout);
            assert_eq!(channels[5].current(now, timeout), quotient);
            let values = frame.archive_values(&[3, 4, 5], &channels, now).unwrap();
            assert_eq!(values[..2], [10.0, f64::from(current) * 6.0]);
            match quotient {
                Some(value) => assert_eq!(values[2], value),
                None => assert!(values[2].is_nan()),
            }
        }
        assert_eq!(channels[5].count, 2);
    }
}
