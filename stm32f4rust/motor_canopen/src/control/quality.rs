//! 按质量信号变化量调整电机速度和推杆位置目标。

use crate::comm::quality::QualitySample;

pub const MIN_BROKEN_RATE: f32 = 0.015;
pub const MAX_BROKEN_RATE: f32 = 0.03;
pub const MIN_IMPURITY_RATE: f32 = 0.02;
pub const MAX_IMPURITY_RATE: f32 = 0.035;
pub const MIN_MOTOR_SPEED: f32 = 1_000.0;
pub const MAX_MOTOR_SPEED: f32 = 3_000.0;
pub const MIN_ACTUATOR_POSITION_MM: f32 = 0.0;
pub const MAX_ACTUATOR_POSITION_MM: f32 = 30.0;

const RATE_STEP: f32 = 0.0003;
const MOTOR_SPEED_STEP_RPM: f32 = 300.0;
const ACTUATOR_POSITION_STEP_MM: f32 = 3.0;
const INITIAL_MOTOR_SPEED: f32 = (MIN_MOTOR_SPEED + MAX_MOTOR_SPEED) / 2.0;
const INITIAL_ACTUATOR_POSITION_MM: f32 =
    (MIN_ACTUATOR_POSITION_MM + MAX_ACTUATOR_POSITION_MM) / 2.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlTargets {
    pub motor_speed_setpoint: f32,
    pub actuator_position_mm: f32,
}

pub struct QualityController {
    previous_sample: Option<QualitySample>,
    motor_speed_setpoint: f32,
    actuator_position_mm: f32,
}

impl QualityController {
    pub const fn new() -> Self {
        Self {
            previous_sample: None,
            motor_speed_setpoint: INITIAL_MOTOR_SPEED,
            actuator_position_mm: INITIAL_ACTUATOR_POSITION_MM,
        }
    }

    /// 每上升 0.03 个百分点，速度目标减 300 RPM、推杆目标减 3 mm；
    /// 下降时反向增加。小于该步长的变化按比例连续调整。
    pub fn targets(&mut self, sample: QualitySample) -> Option<ControlTargets> {
        if !sample.broken_rate.is_finite() || !sample.impurity_rate.is_finite() {
            return None;
        }
        let sample = QualitySample {
            broken_rate: sample.broken_rate.clamp(MIN_BROKEN_RATE, MAX_BROKEN_RATE),
            impurity_rate: sample
                .impurity_rate
                .clamp(MIN_IMPURITY_RATE, MAX_IMPURITY_RATE),
        };

        if let Some(previous) = self.previous_sample {
            self.motor_speed_setpoint = (self.motor_speed_setpoint
                - (sample.broken_rate - previous.broken_rate) / RATE_STEP * MOTOR_SPEED_STEP_RPM)
                .clamp(MIN_MOTOR_SPEED, MAX_MOTOR_SPEED);
            self.actuator_position_mm = (self.actuator_position_mm
                - (sample.impurity_rate - previous.impurity_rate) / RATE_STEP
                    * ACTUATOR_POSITION_STEP_MM)
                .clamp(MIN_ACTUATOR_POSITION_MM, MAX_ACTUATOR_POSITION_MM);
        }
        self.previous_sample = Some(sample);

        Some(ControlTargets {
            motor_speed_setpoint: self.motor_speed_setpoint,
            actuator_position_mm: self.actuator_position_mm,
        })
    }

    pub fn reset(&mut self) {
        self.previous_sample = None;
        self.motor_speed_setpoint = INITIAL_MOTOR_SPEED;
        self.actuator_position_mm = INITIAL_ACTUATOR_POSITION_MM;
    }
}

impl Default for QualityController {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(broken_rate: f32, impurity_rate: f32) -> QualitySample {
        QualitySample {
            broken_rate,
            impurity_rate,
        }
    }

    fn assert_targets(target: ControlTargets, speed: f32, position_mm: f32) {
        assert!((target.motor_speed_setpoint - speed).abs() < 0.01);
        assert!((target.actuator_position_mm - position_mm).abs() < 0.001);
    }

    #[test]
    fn initializes_at_midpoint_then_adjusts_by_rate_delta() {
        let mut controller = QualityController::new();
        let first = controller.targets(sample(0.02, 0.0275)).unwrap();
        assert_eq!(
            first,
            ControlTargets {
                motor_speed_setpoint: 2_000.0,
                actuator_position_mm: 15.0,
            }
        );

        let increased = controller.targets(sample(0.0203, 0.0278)).unwrap();
        assert_targets(increased, 1_700.0, 12.0);

        let decreased = controller.targets(sample(0.0197, 0.0272)).unwrap();
        assert_targets(decreased, 2_300.0, 18.0);
    }

    #[test]
    fn clamps_measurements_and_targets_to_configured_ranges() {
        let mut controller = QualityController::new();
        controller.targets(sample(0.02, 0.0275)).unwrap();

        let lower = controller.targets(sample(0.03, 0.035)).unwrap();
        assert_eq!(lower.motor_speed_setpoint, MIN_MOTOR_SPEED);
        assert_eq!(lower.actuator_position_mm, MIN_ACTUATOR_POSITION_MM);

        let upper = controller.targets(sample(0.0, 0.0)).unwrap();
        assert_eq!(upper.motor_speed_setpoint, MAX_MOTOR_SPEED);
        assert_eq!(upper.actuator_position_mm, MAX_ACTUATOR_POSITION_MM);
    }

    #[test]
    fn resets_baseline_and_rejects_non_finite_samples() {
        let mut controller = QualityController::new();
        assert!(controller.targets(sample(f32::NAN, 0.03)).is_none());
        controller.targets(sample(0.02, 0.0275)).unwrap();
        controller.targets(sample(0.0203, 0.0278)).unwrap();
        controller.reset();

        let target = controller.targets(sample(0.025, 0.03)).unwrap();
        assert_eq!(target.motor_speed_setpoint, INITIAL_MOTOR_SPEED);
        assert_eq!(target.actuator_position_mm, INITIAL_ACTUATOR_POSITION_MM);
    }
}
