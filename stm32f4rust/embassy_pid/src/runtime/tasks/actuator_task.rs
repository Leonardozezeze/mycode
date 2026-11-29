//! 独占推杆驱动，处理动作请求和中途停止。

use crate::drivers::liner_actuator::{LinearActuator, MotionError, SPEED_MM_PER_SECOND};
use core::cell::Cell;
use embassy_futures::select::{Either, select};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex},
    signal::Signal,
};
use embassy_time::Instant;

pub(in crate::runtime) enum ActuatorCommand {
    Home,
    ExtendFor(u32),
    RetractFor(u32),
    ExtendMm(f32),
    RetractMm(f32),
    MoveTo(f32),
    SetPosition(f32),
}

enum Request {
    Execute(ActuatorCommand),
    Stop,
    Hold,
}

#[derive(Clone, Copy)]
pub(in crate::runtime) enum Outcome {
    Done,
    Cancelled,
    Error(MotionError),
}

#[derive(Clone, Copy)]
pub(in crate::runtime) struct ActuatorStatus {
    pub busy: bool,
    pub position_mm: Option<f32>,
    pub outcome: Option<Outcome>,
    automatic: bool,
}

static REQUEST: Signal<CriticalSectionRawMutex, Request> = Signal::new();
static STATUS: Mutex<CriticalSectionRawMutex, Cell<ActuatorStatus>> =
    Mutex::new(Cell::new(ActuatorStatus {
        busy: false,
        position_mm: None,
        outcome: None,
        automatic: false,
    }));

pub(in crate::runtime) fn submit(command: ActuatorCommand) -> bool {
    submit_request(command, false)
}

pub(super) fn submit_automatic(target_mm: f32) -> bool {
    submit_request(ActuatorCommand::MoveTo(target_mm), true)
}

fn submit_request(command: ActuatorCommand, automatic: bool) -> bool {
    STATUS.lock(|cell| {
        let mut status = cell.get();
        if status.busy {
            return false;
        }
        status.busy = true;
        status.outcome = None;
        status.automatic = automatic;
        cell.set(status);
        REQUEST.signal(Request::Execute(command));
        true
    })
}

pub(in crate::runtime) fn request_stop() {
    interrupt_if_busy(false, Request::Stop);
}

pub(super) fn stop_automatic() {
    interrupt_if_busy(true, Request::Stop);
}

pub(super) fn hold_automatic() {
    interrupt_if_busy(true, Request::Hold);
}

fn interrupt_if_busy(automatic_only: bool, request: Request) {
    STATUS.lock(|cell| {
        let status = cell.get();
        if status.busy && (!automatic_only || status.automatic) {
            // 中断请求可覆盖尚未执行的动作，或唤醒正在等待的动作。
            REQUEST.signal(request);
        }
    });
}

pub(in crate::runtime) fn status() -> ActuatorStatus {
    STATUS.lock(Cell::get)
}

#[embassy_executor::task]
pub async fn actuator_task(mut actuator: LinearActuator) {
    loop {
        let outcome = match REQUEST.wait().await {
            Request::Stop | Request::Hold => Outcome::Cancelled,
            Request::Execute(command) => {
                let position_before = match &command {
                    ActuatorCommand::MoveTo(target) => actuator
                        .estimated_position_mm()
                        .map(|from| (from, *target, Instant::now())),
                    _ => None,
                };
                // 取消动作时驱动通过 Drop 释放 K1/K2。
                match select(REQUEST.wait(), execute(&mut actuator, command)).await {
                    Either::First(Request::Hold) => {
                        if let Some((from, target, started_at)) = position_before {
                            let travel = started_at.elapsed().as_micros() as f32
                                * (SPEED_MM_PER_SECOND / 1_000_000.0);
                            let delta = target - from;
                            let position = from + delta.signum() * travel.min(delta.abs());
                            // 正负两个方向均限制在这次动作的起点和目标之间。
                            let _ = actuator.set_position_mm(
                                position.clamp(from.min(target), from.max(target)),
                            );
                        }
                        Outcome::Cancelled
                    }
                    Either::First(_) => Outcome::Cancelled,
                    Either::Second(Ok(())) => Outcome::Done,
                    Either::Second(Err(error)) => Outcome::Error(error),
                }
            }
        };

        STATUS.lock(|cell| {
            REQUEST.reset();
            cell.set(ActuatorStatus {
                busy: false,
                position_mm: actuator.estimated_position_mm(),
                outcome: Some(outcome),
                automatic: false,
            });
        });
    }
}

async fn execute(
    actuator: &mut LinearActuator,
    command: ActuatorCommand,
) -> Result<(), MotionError> {
    match command {
        ActuatorCommand::Home => {
            actuator.home().await;
            Ok(())
        }
        ActuatorCommand::ExtendFor(ms) => actuator.extend_for(ms).await,
        ActuatorCommand::RetractFor(ms) => actuator.retract_for(ms).await,
        ActuatorCommand::ExtendMm(mm) => actuator.extend_mm(mm).await,
        ActuatorCommand::RetractMm(mm) => actuator.retract_mm(mm).await,
        ActuatorCommand::MoveTo(mm) => actuator.move_to(mm).await,
        ActuatorCommand::SetPosition(mm) => actuator.set_position_mm(mm),
    }
}
