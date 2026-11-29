use super::{Command, CommandError, Reply};

pub(super) const PING: Command = Command {
    name: "ping",
    help: "检查设备是否在线",
    run: cmd_ping,
};
pub(super) const ECHO: Command = Command {
    name: "echo",
    help: "打印字符",
    run: cmd_echo,
};
pub(super) const SHELL_INFO: Command = Command {
    name: "shell-info",
    help: "显示串口 Shell 配置和命令帮助",
    run: cmd_shell_info,
};

fn cmd_ping(_: &str) -> Reply {
    Reply::text("pong")
}

fn cmd_echo(args: &str) -> Reply {
    Reply::text(args)
}

fn cmd_shell_info(args: &str) -> Reply {
    if args.is_empty() {
        Reply::ShellInfo
    } else {
        Reply::Error(CommandError::InvalidArguments)
    }
}
