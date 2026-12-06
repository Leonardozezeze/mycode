//! 应用层：启动调试串口、心跳和 CAN 任务。
use crate::{
    drivers::{can::CanLink, canopen::Canopen},
    runtime::{
        board::Devices,
        shell::commands::{bind_can1, bind_motor_canopen, bind_uart1},
        tasks::{actuator_task, can_task, heartbeat, quality_control, uart_shell_task},
    },
};
use embassy_executor::Spawner;
use embassy_stm32::can::Can;

static CAN1_LINK: CanLink = CanLink::new();
static CAN1_CANOPEN: Canopen = Canopen::new(&CAN1_LINK);

pub async fn run(devices: Devices, spawner: Spawner) -> ! {
    bind_uart1(devices.uart1);
    spawner
        .spawn(uart_shell_task::uart_shell_task(devices.uart1))
        .expect("failed to spawn UART shell task");

    spawner
        .spawn(heartbeat::heartbeat_task(devices.green_led))
        .expect("failed to spawn heartbeat task");
    spawner
        .spawn(can_start_task(
            devices.can,
            devices.uart1,
            devices.actuator,
            spawner,
        ))
        .expect("failed to spawn CAN startup task");

    // 主任务挂起，保留红灯句柄；panic 仍走独立的 PAC 接管路径。
    core::future::pending().await
}

#[embassy_executor::task]
async fn can_start_task(
    mut can: Can<'static>,
    uart: &'static crate::drivers::uart::UartLink,
    actuator: crate::drivers::liner_actuator::LinearActuator,
    spawner: Spawner,
) {
    let can_link = &CAN1_LINK;
    can.enable().await;
    let (tx, rx) = can.split();
    spawner
        .spawn(can_task::can_tx_task(tx, can_link))
        .expect("can_tx_task init failed");
    CAN1_CANOPEN.spawn(spawner, rx);
    bind_can1(can_link);
    bind_motor_canopen(&CAN1_CANOPEN);
    spawner
        .spawn(quality_control::quality_control_task(&CAN1_CANOPEN, uart))
        .expect("quality_control_task init failed");
    spawner
        .spawn(actuator_task::actuator_task(actuator, &CAN1_CANOPEN, uart))
        .expect("actuator_task init failed");

    // 保持 CAN 句柄存活，避免 Drop 重置正在收发的外设。
    core::future::pending().await
}
