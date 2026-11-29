use super::{Command, CommandError, Reply, Request};
use crate::runtime::tasks::automatic;

pub(super) const AUTOMODE_ACTIVE: &str = "automode active, use automode off";

pub(super) const AUTOMODE: Command = Command {
    name: "automode",
    help: "automode [on|off] 查询或启停自动调整，off 保持转速和推杆位置",
    can_opcode: None,
    run: cmd_automode,
};

fn cmd_automode(request: Request<'_>) -> Reply {
    let Request::Uart(args) = request else {
        return Reply::Error(CommandError::InvalidArguments);
    };
    match args.trim() {
        "" => {}
        "on" => automatic::set_enabled(true),
        "off" => automatic::set_enabled(false),
        _ => return Reply::Error(CommandError::InvalidArguments),
    }

    Reply::text(if automatic::is_enabled() {
        "automode=on"
    } else {
        "automode=off"
    })
}
