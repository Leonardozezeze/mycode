use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Result};
use station_protocol::codec::{decode_field, extract_field, DataType};
use station_protocol::{ProjectConfig, SignalSource};

pub struct Field {
    pub(crate) slot: usize,
    offset: u32,
    width: u32,
    data_type: DataType,
    scale: f64,
    bias: f64,
}

#[derive(Clone, Default)]
pub struct Channel {
    value: Option<f64>,
    received: Option<(Instant, u64)>,
    count: u64,
    mean: f64,
    min: f64,
    max: f64,
}

impl Channel {
    pub fn update(&mut self, value: Option<f64>, time: (Instant, u64)) {
        self.value = value.filter(|v| v.is_finite());
        if let Some(value) = self.value {
            self.received = Some(time);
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
        self.received
            .filter(|(at, _)| now.saturating_duration_since(*at) < timeout)?;
        self.value
    }

    pub fn last_valid_ms(&self) -> Option<u64> {
        self.received.map(|(_, ms)| ms)
    }

    pub fn aggregates(&self) -> [Option<f64>; 4] {
        if self.count == 0 {
            [None; 4]
        } else {
            [self.mean, self.min, self.max, self.max - self.min].map(|v| v.is_finite().then_some(v))
        }
    }
}

pub type Plan = HashMap<u32, Vec<Field>>;

pub fn compile(config: &ProjectConfig) -> Result<Plan> {
    for chart in &config.charts {
        if !chart.auto_y && chart.y_min >= chart.y_max {
            bail!("图表 {} 的 Y 轴上下限无效", chart.id);
        }
    }
    let mut plan = Plan::new();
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
        plan.entry(cob_id).or_default().push(Field {
            slot,
            offset: address.offset,
            width: address.bits,
            data_type,
            scale: signal.scale,
            bias: signal.bias,
        });
    }
    Ok(plan)
}

pub fn update(fields: &[Field], payload: &[u8], channels: &mut [Channel], time: (Instant, u64)) {
    for field in fields {
        let value = extract_field(payload, field.offset, field.width)
            .and_then(|raw| decode_field(field.data_type, raw, field.width))
            .map(|value| value * field.scale + field.bias);
        channels[field.slot].update(value, time);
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
        let fields = &plan[&0x190];
        let now = Instant::now();
        let timeout = Duration::from_secs(1);
        let mut channels = vec![Channel::default(); 2];
        let payload = [0.25f32.to_le_bytes(), 0.125f32.to_le_bytes()].concat();
        update(fields, &payload, &mut channels, (now, 123));
        assert_eq!(channels[0].current(now, timeout), Some(25.0));
        assert_eq!(channels[1].current(now, timeout), Some(12.5));
        update(fields, &payload[..4], &mut channels, (now, 124));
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
}
