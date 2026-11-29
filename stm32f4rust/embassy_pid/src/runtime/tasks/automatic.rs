//! 根据最新品质数据调整电机和推杆目标。

use super::{actuator_task, speed_control};
use crate::{
    comm::telemetry::QualitySample,
    drivers::liner_actuator::STROKE_MM,
    runtime::config::{
        automatic::{
            ACTUATOR_HYSTERESIS_MM, ACTUATOR_STEP_MM, BROKEN_MAX, BROKEN_MIN, IMPURITY_MAX,
            IMPURITY_MIN, MIN_SPEED_RPM, QUALITY_TIMEOUT_MS, UPDATE_PERIOD_MS,
        },
        speed::SPEED_TARGET_MAX_RPM,
    },
};
use core::cell::Cell;
use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex};
use embassy_time::{Duration, Instant, Timer};

#[derive(Clone, Copy)]
enum Mode {
    Off,
    WaitingForQuality(Instant),
    Active,
}

#[derive(Clone, Copy)]
struct State {
    mode: Mode,
    latest: Option<(QualitySample, Instant)>,
}

static STATE: Mutex<CriticalSectionRawMutex, Cell<State>> = Mutex::new(Cell::new(State {
    mode: Mode::Off,
    latest: None,
}));

pub(super) fn receive_quality(sample: QualitySample, timestamp: Instant) {
    STATE.lock(|cell| {
        let mut state = cell.get();
        state.latest = Some((sample, timestamp));
        cell.set(state);
    });
}

pub(in crate::runtime) fn is_enabled() -> bool {
    STATE.lock(|cell| !matches!(cell.get().mode, Mode::Off))
}

pub(in crate::runtime) fn set_enabled(enabled: bool) {
    let previously_enabled = replace_enabled(enabled);
    if previously_enabled && !enabled {
        // 保留当前 PID 目标，只停止自动调整并保持推杆位置。
        actuator_task::hold_automatic();
    }
}

pub(in crate::runtime) fn disarm_for_stop() {
    if replace_enabled(false) {
        stop_outputs();
    } else {
        actuator_task::stop_automatic();
    }
}

fn replace_enabled(enabled: bool) -> bool {
    STATE.lock(|cell| {
        let mut state = cell.get();
        let previously_enabled = !matches!(state.mode, Mode::Off);
        if previously_enabled != enabled {
            state.mode = if enabled {
                Mode::WaitingForQuality(Instant::now())
            } else {
                Mode::Off
            };
            cell.set(state);
        }
        previously_enabled
    })
}

#[embassy_executor::task]
pub async fn automatic_task() {
    let period = Duration::from_millis(UPDATE_PERIOD_MS);
    loop {
        Timer::after(period).await;
        update(Instant::now());
    }
}

fn update(now: Instant) {
    let timeout = Duration::from_millis(QUALITY_TIMEOUT_MS);
    let (mode, latest) = STATE.lock(|cell| {
        let mut state = cell.get();
        let mode = state.mode;
        let latest = state
            .latest
            .filter(|(_, received)| now.saturating_duration_since(*received) < timeout);
        if matches!(mode, Mode::WaitingForQuality(_)) && latest.is_some() {
            state.mode = Mode::Active;
            cell.set(state);
        }
        (mode, latest)
    });
    if matches!(mode, Mode::Off) {
        return;
    }

    let Some((quality, _)) = latest else {
        // 首帧等待期保留原输出，接管后继续按最近一帧的时间判断超时。
        let waiting = matches!(mode, Mode::WaitingForQuality(start) if now.saturating_duration_since(start) < timeout);
        if !waiting {
            stop_outputs();
        }
        return;
    };

    let speed_fraction = decreasing_fraction(quality.broken_ratio, BROKEN_MIN, BROKEN_MAX);
    let rpm = MIN_SPEED_RPM + speed_fraction * (SPEED_TARGET_MAX_RPM - MIN_SPEED_RPM);
    if speed_control::set_target_rpm(rpm) {
        speed_control::set_pid_enabled(true);
    }

    let actuator_fraction = decreasing_fraction(quality.impurity_ratio, IMPURITY_MIN, IMPURITY_MAX);
    let requested_mm = actuator_fraction * STROKE_MM;
    let actuator = actuator_task::status();
    if !actuator.busy
        && let Some(position_mm) = actuator.position_mm
        && let Some(target_mm) = actuator_target(requested_mm, position_mm)
    {
        actuator_task::submit_automatic(target_mm);
    }
}

fn actuator_target(requested_mm: f32, position_mm: f32) -> Option<f32> {
    let current_detent = nearest_detent(position_mm);
    let target_detent = nearest_detent(requested_mm);
    let switch_threshold = ACTUATOR_STEP_MM / 2.0 + ACTUATOR_HYSTERESIS_MM;
    (target_detent != current_detent && (requested_mm - current_detent).abs() >= switch_threshold)
        .then_some(target_detent)
}

fn nearest_detent(position_mm: f32) -> f32 {
    let step = (position_mm / ACTUATOR_STEP_MM + 0.5) as u32;
    (step as f32 * ACTUATOR_STEP_MM).min(STROKE_MM)
}

fn decreasing_fraction(value: f32, min: f32, max: f32) -> f32 {
    ((max - value) / (max - min)).clamp(0.0, 1.0)
}

fn stop_outputs() {
    speed_control::set_target_rpm(0.0);
    actuator_task::stop_automatic();
}
