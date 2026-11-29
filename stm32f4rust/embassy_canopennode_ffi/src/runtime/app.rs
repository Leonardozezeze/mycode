//! 应用层：启动调试串口、心跳和 CAN 任务。
use crate::{
    comm::canopen,
    drivers::can::CanLink,
    runtime::{
        board::Devices,
        config::can::CAN1_BITRATE,
        shell::commands::{bind_can1, bind_uart1},
        tasks::{can_task, heartbeat, uart_shell_task},
    },
};
use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_stm32::can::{Can, Id};
use embassy_time::{Duration, Instant, Ticker};

static CAN1_LINK: CanLink = CanLink::new();

// SAFETY: C 侧在整个调用期间提供至少 dlc 个可读字节。
#[unsafe(no_mangle)]
unsafe extern "C" fn rust_can_try_send(id: u16, dlc: u8, data: *const u8) -> i32 {
    if dlc > 8 || data.is_null() {
        return -1;
    }

    let payload = unsafe { core::slice::from_raw_parts(data, usize::from(dlc)) };
    let Ok(frame) = embassy_stm32::can::Frame::new_standard(id, payload) else {
        return -1;
    };

    match CAN1_LINK.try_send(frame) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

pub async fn run(devices: Devices, spawner: Spawner) -> ! {
    bind_uart1(devices.uart1);
    spawner
        .spawn(uart_shell_task::uart_shell_task(devices.uart1))
        .expect("failed to spawn UART shell task");

    spawner
        .spawn(heartbeat::heartbeat_task(devices.green_led))
        .expect("failed to spawn heartbeat task");
    spawner
        .spawn(can_start_task(devices.can, spawner))
        .expect("failed to spawn CAN startup task");

    // 主任务挂起，保留红灯句柄；panic 仍走独立的 PAC 接管路径。
    core::future::pending().await
}

#[embassy_executor::task]
async fn can_start_task(mut can: Can<'static>, spawner: Spawner) {
    let can_link = &CAN1_LINK;
    can.set_tx_fifo_scheduling(true);
    can.enable().await;
    let (tx, rx) = can.split();
    spawner
        .spawn(can_task::can_tx_task(tx, can_link))
        .expect("can_tx_task init failed");
    spawner
        .spawn(can_task::can_rx_task(rx, can_link))
        .expect("can_rx_task init failed");
    bind_can1(can_link);

    let bitrate_kbps =
        u16::try_from(CAN1_BITRATE / 1_000).expect("CAN bitrate exceeds u16 in kbit/s");
    init_canopen(bitrate_kbps);

    let mut previous_us = Instant::now().as_micros();
    let mut ticker = Ticker::every(Duration::from_millis(1));
    loop {
        if let Either::Second(event) = select(ticker.next(), can_link.receive()).await {
            let Ok(envelope) = event else {
                continue;
            };
            let frame = envelope.frame;
            let Id::Standard(id) = *frame.id() else {
                continue;
            };
            let header = frame.header();
            if header.rtr() || header.len() > 8 {
                continue;
            }

            let data = frame.data();
            // SAFETY: 此任务独占协议栈，C 在调用期间复制帧数据。
            unsafe { canopen::canopen_receive(id.as_raw(), header.len(), data.as_ptr()) };
        }

        // 及时处理接收回调登记的 NMT/SDO 请求，再接收下一帧。
        let now_us = Instant::now().as_micros();
        let elapsed_us = u32::try_from(now_us - previous_us).unwrap_or(u32::MAX);
        previous_us = now_us;

        // SAFETY: 初始化已成功，只有此任务访问 CANopenNode 实例。
        let reset = unsafe { canopen::canopen_process(elapsed_us) };
        match reset {
            canopen::RESET_NONE => {}
            canopen::RESET_COMMUNICATION => {
                can_link.discard_queued_frames().await;
                init_canopen(bitrate_kbps);
                let now = Instant::now();
                previous_us = now.as_micros();
                ticker.reset_at(now);
            }
            canopen::RESET_NODE => cortex_m::peripheral::SCB::sys_reset(),
            _ => panic!("unexpected CANopen reset request: {reset}"),
        }
    }
}

fn init_canopen(bitrate_kbps: u16) {
    // SAFETY: CAN 启动任务独占调用，CANopenNode 使用单个静态实例。
    let result = unsafe { canopen::canopen_init(1, bitrate_kbps) };
    assert_eq!(result, 0, "CANopen init failed");
}
