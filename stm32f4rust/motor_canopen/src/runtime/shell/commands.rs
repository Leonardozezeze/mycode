use crate::runtime::config::uart::UART_TX_MESSAGE_BYTES;
use core::fmt::{self, Write};

mod automode_commands;
mod can_commands;
pub(super) mod motor_commands;
mod system;
mod uart_commands;

static COMMANDS: &[Command] = &[
    system::PING,
    system::ECHO,
    uart_commands::UART_STATS,
    can_commands::CAN_STATS,
    automode_commands::AUTOMODE,
    motor_commands::MOTOR,
    system::SHELL_INFO,
];

pub(in crate::runtime) use can_commands::bind_can1;
pub(in crate::runtime) use motor_commands::bind_motor_canopen;
pub(in crate::runtime) use uart_commands::bind_uart1;

// Shell 在发送回复时还要追加 CRLF。
const REPLY_TEXT_BYTES: usize = UART_TX_MESSAGE_BYTES - 2;

struct Command {
    name: &'static str,
    // 帮助文本使用单行，供 <命令> help 和 shell-info 共用。
    help: &'static str,
    run: fn(&str) -> Reply,
}

pub(super) enum Reply {
    Text(heapless::String<REPLY_TEXT_BYTES>),
    ShellInfo,
    Motor(motor_commands::MotorRequest),
    Error(CommandError),
}

pub(super) enum CommandError {
    UnknownCommand,
    InvalidArguments,
    ReplyTooLong,
    Unavailable(&'static str),
}

impl Reply {
    fn text(text: &str) -> Self {
        Self::formatted(format_args!("{text}"))
    }

    fn formatted(args: fmt::Arguments<'_>) -> Self {
        let mut text = heapless::String::new();
        match text.write_fmt(args) {
            Ok(()) => Self::Text(text),
            Err(_) => Self::Error(CommandError::ReplyTooLong),
        }
    }
}

pub(super) fn command_info() -> impl Iterator<Item = (&'static str, &'static str)> {
    COMMANDS.iter().map(|entry| (entry.name, entry.help))
}

pub(super) fn execute(text: &str) -> Reply {
    let text = text.trim();
    let (command, args) = text.split_once(' ').unwrap_or((text, ""));
    let Some(entry) = COMMANDS.iter().find(|entry| entry.name == command) else {
        return Reply::Error(CommandError::UnknownCommand);
    };

    if args == "help" {
        Reply::text(entry.help)
    } else {
        (entry.run)(args)
    }
}
