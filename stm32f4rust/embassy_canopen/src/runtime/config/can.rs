//! CAN 总线和发送队列参数。

/// CAN1 总线位速率，单位为 bit/s。
pub const CAN1_BITRATE: u32 = 500_000;
/// CAN 发送队列容量，按帧计数。
pub const CAN_TX_QUEUE_CAPACITY: usize = 4;

const _: () = assert!(
    CAN_TX_QUEUE_CAPACITY > 0,
    "CAN TX queue capacity must be positive"
);
