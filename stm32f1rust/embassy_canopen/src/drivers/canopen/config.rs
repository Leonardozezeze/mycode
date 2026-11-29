//! 本机 CANopen 节点及远程 NMT、SDO 参数。

/// 本机 CANopen 节点地址，范围为 1..=127。
pub(crate) const CANOPEN_NODE_ID: u8 = 0x10;
/// NMT 命令从入队到完成发送的时限。
pub(super) const CANOPEN_NMT_TX_TIMEOUT_MS: u64 = 100;
/// 远程 SDO 一笔传输的总时限，包含各段的发送和应答。
pub(super) const CANOPEN_SDO_TIMEOUT_MS: u64 = 100;
