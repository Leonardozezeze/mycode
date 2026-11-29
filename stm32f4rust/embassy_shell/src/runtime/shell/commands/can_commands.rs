use super::{Command, CommandError, Reply};
use crate::drivers::can::CanLink;
use embassy_sync::once_lock::OnceLock;

static CAN1: OnceLock<&'static CanLink> = OnceLock::new();

pub(in crate::runtime) fn bind_can1(can: &'static CanLink) {
    assert!(CAN1.init(can).is_ok(), "CAN1 diagnostics already bound");
}

pub(super) const CAN_STATS: Command = Command {
    name: "can-stats",
    help: "can-stats 显示摘要，errors 显示分类错误计数，status 显示启动状态",
    run: cmd_can_stats,
};

fn cmd_can_stats(args: &str) -> Reply {
    let args = args.trim();
    let can = CAN1.try_get();
    if args == "status" {
        return Reply::text(if can.is_some() {
            "CAN1 ready"
        } else {
            "CAN1 synchronizing"
        });
    }

    let Some(can) = can else {
        return Reply::Error(CommandError::Unavailable("CAN1 synchronizing"));
    };

    let stats = can.stats();
    match args {
        "errors" => {
            let errors = stats.bus_errors;
            Reply::formatted(format_args!(
                "stuff={} form={} ack={} recessive={} dominant={} crc={} software={}",
                errors.stuff,
                errors.form,
                errors.ack,
                errors.bit_recessive,
                errors.bit_dominant,
                errors.crc,
                errors.software,
            ))
        }
        _ => Reply::formatted(format_args!(
            "bus_error_events={} last_bus_error={} tx_queue_full={}",
            stats.bus_error_events,
            stats.last_bus_error.unwrap_or("none"),
            stats.tx_queue_full,
        )),
    }
}
