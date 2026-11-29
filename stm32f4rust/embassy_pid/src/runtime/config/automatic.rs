//! 自动调整的试验映射和更新周期。

pub const UPDATE_PERIOD_MS: u64 = 1_000;
pub const QUALITY_TIMEOUT_MS: u64 = 2_000;

/// 破碎率从 1.5% 升至 3.3% 时，目标转速从允许的最高转速降至 50 RPM。
pub const BROKEN_MIN: f32 = 0.015;
pub const BROKEN_MAX: f32 = 0.033;
pub const MIN_SPEED_RPM: f32 = 50.0;

/// 含杂率从 2% 升至 4% 时，目标伸出量从满行程降至 0 mm。
pub const IMPURITY_MIN: f32 = 0.020;
pub const IMPURITY_MAX: f32 = 0.040;
/// 自动伸出目标按 5 mm 分档，过档位中点后再多走 0.5 mm 才换档。
pub const ACTUATOR_STEP_MM: f32 = 5.0;
pub const ACTUATOR_HYSTERESIS_MM: f32 = 0.5;
