//! 生成用于联调的含杂率和破碎率。

use tinyrand::{Rand, Seeded, Wyrand};

const SEED: u64 = 0x9E37_79B9_7F4A_7C15;
const STEP: f32 = 0.007;
const SPIKE_PER_MILLE: u64 = 30;

pub(crate) struct QualityRates {
    pub(crate) impurity: f32,
    pub(crate) broken: f32,
}

pub(crate) struct VirtualSensor {
    impurity: Rate,
    broken: Rate,
    rng: Wyrand,
}

impl VirtualSensor {
    pub(crate) fn new() -> Self {
        Self {
            impurity: Rate::new(0.020, 0.040),
            broken: Rate::new(0.015, 0.033),
            rng: Wyrand::seed(SEED),
        }
    }

    pub(crate) fn rates(&self) -> QualityRates {
        QualityRates {
            impurity: self.impurity.value,
            broken: self.broken.value,
        }
    }

    pub(crate) fn update(&mut self) {
        self.broken.update(&mut self.rng);
        self.impurity.update(&mut self.rng);
    }
}

struct Rate {
    min: f32,
    max: f32,
    value: f32,
}

impl Rate {
    fn new(min: f32, max: f32) -> Self {
        Self {
            min,
            max,
            value: (min + max) / 2.0,
        }
    }

    fn update(&mut self, rng: &mut Wyrand) {
        let mut delta = signed_unit(rng) * STEP * self.value;
        if rng.next_u64() % 1000 < SPIKE_PER_MILLE {
            delta += signed_unit(rng) * STEP * self.value * 3.0;
        }

        self.value += delta;
        // 越界时向范围内反弹，再钳制到合法区间。
        if self.value < self.min {
            self.value = self.min + (self.min - self.value) * 0.3;
        }
        if self.value > self.max {
            self.value = self.max - (self.value - self.max) * 0.3;
        }
        self.value = self.value.clamp(self.min, self.max);
    }
}

/// 从随机数的高 24 位取 [-1.0, 1.0) 内的均匀值。
fn signed_unit(rng: &mut Wyrand) -> f32 {
    let fraction = (rng.next_u64() >> 40) as f32 / (1_u32 << 24) as f32;
    fraction * 2.0 - 1.0
}
