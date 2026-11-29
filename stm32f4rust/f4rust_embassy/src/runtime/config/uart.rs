//! UART 任务和收发队列参数。

/// UART 后台收发任务各自允许同时运行的串口数量。
pub const UART_TASK_POOL_SIZE: usize = 2;

/// 队列按整条消息计数，容量固定，不使用堆分配。
pub const UART_TX_QUEUE_CAPACITY: usize = 8;
pub const UART_TX_MESSAGE_BYTES: usize = 128;
pub const UART_RX_QUEUE_CAPACITY: usize = 4;
pub const UART_RX_CHUNK_BYTES: usize = 64;
