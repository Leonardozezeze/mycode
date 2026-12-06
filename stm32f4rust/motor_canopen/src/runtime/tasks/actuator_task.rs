//! 推杆上电回零、目标位置控制和估算距离 TPDO 发布。

use core::sync::atomic::{AtomicBool, Ordering};
use embassy_futures::select::{Either3, select3};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Duration, Ticker};

use crate::drivers::{
    canopen::Canopen,
    liner_actuator::LinearActuator,
    uart::{UartLink, uart_print},
};

static AUTOMATIC: Signal<CriticalSectionRawMutex, bool> = Signal::new();
static TARGET_MM: Signal<CriticalSectionRawMutex, f32> = Signal::new();
static AUTO_MODE: AtomicBool = AtomicBool::new(false);

pub fn set_automatic(enabled: bool) {
    AUTO_MODE.store(enabled, Ordering::Release);
    AUTOMATIC.signal(enabled);
}

pub fn set_target_mm(target_mm: f32) {
    if AUTO_MODE.load(Ordering::Acquire) {
        TARGET_MM.signal(target_mm);
    }
}

#[embassy_executor::task]
pub async fn actuator_task(
    mut actuator: LinearActuator,
    canopen: &'static Canopen,
    uart: &'static UartLink,
) {
    let _ = uart_print!(uart, "actuator homing on PC3\r\n");
    actuator.home().await;
    publish_distance(&actuator, canopen);
    let _ = uart_print!(uart, "actuator homed; estimated position=0mm\r\n");

    let mut automatic = false;
    let mut ticker = Ticker::every(Duration::from_secs(1));
    loop {
        match select3(ticker.next(), AUTOMATIC.wait(), TARGET_MM.wait()).await {
            Either3::First(()) => publish_distance(&actuator, canopen),
            Either3::Second(enabled) => automatic = enabled,
            Either3::Third(target_mm) if automatic && AUTO_MODE.load(Ordering::Acquire) => {
                match actuator.move_to(target_mm).await {
                    Ok(()) => publish_distance(&actuator, canopen),
                    Err(error) => {
                        actuator.stop();
                        let _ = uart_print!(uart, "actuator move failed: {error:?}\r\n");
                    }
                }
            }
            Either3::Third(_) => {}
        }
    }
}

fn publish_distance(actuator: &LinearActuator, canopen: &Canopen) {
    if let Some(distance_mm) = actuator.estimated_position_mm() {
        canopen.update_actuator_distance(distance_mm);
    }
}
