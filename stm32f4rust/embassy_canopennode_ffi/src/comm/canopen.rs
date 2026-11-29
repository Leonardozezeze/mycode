pub(crate) const RESET_NONE: u8 = 0;
pub(crate) const RESET_COMMUNICATION: u8 = 1;
pub(crate) const RESET_NODE: u8 = 2;

unsafe extern "C" {
    pub(crate) fn canopen_init(node_id: u8, bitrate_kbps: u16) -> i32;
    pub(crate) fn canopen_process(elapsed_us: u32) -> u8;
    pub(crate) fn canopen_receive(id: u16, dlc: u8, data: *const u8);
}
