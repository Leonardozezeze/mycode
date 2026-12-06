use super::{Command, CommandError, Reply};
use crate::runtime::tasks::quality_control::set_auto_mode;

pub(super) const AUTOMODE: Command = Command {
    name: "automode",
    help: "automode on|off 启用或关闭每秒一次的质量智能调速",
    run: cmd_automode,
};

fn cmd_automode(args: &str) -> Reply {
    match args.trim() {
        "on" => {
            set_auto_mode(true);
            Reply::text("automode on; motor will be controlled at 1 Hz")
        }
        "off" => {
            set_auto_mode(false);
            Reply::text("automode off; motor stop requested")
        }
        _ => Reply::Error(CommandError::InvalidArguments),
    }
}
