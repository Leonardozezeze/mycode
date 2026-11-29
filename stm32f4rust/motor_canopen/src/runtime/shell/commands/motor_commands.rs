use canopen_rs::NodeId;
use embassy_sync::once_lock::OnceLock;

use super::{Command, CommandError, Reply};
use crate::drivers::{canopen::Canopen,ytch::YtchDrive};

static MOTOR_CANOPEN: OnceLock<&'static Canopen> = OnceLock::new();

pub(in crate::runtime) fn bind_motor_canopen(canopen: &'static Canopen) {
    assert!(
        MOTOR_CANOPEN.init(canopen).is_ok(),
        "motor CANopen service already bound"
    );
}

pub(super) const MOTOR: Command = Command {
    name: "motor",
    help: "motor <node> start|status|enable|disable|mode <code>|speed [value]|position [abs|rel <value>]",
    run: cmd_motor,
};

pub(in crate::runtime::shell) struct MotorRequest {
    node: NodeId,
    action: MotorAction,
}

enum MotorAction {
    Start,
    Status,
    Enable,
    Disable,
    Mode(i8),
    ReadSpeed,
    SetSpeed(i32),
    ReadPosition,
    SetPosition { value: i32, relative: bool },
}

fn cmd_motor(args: &str) -> Reply {
    match parse(args) {
        Some(request) => Reply::Motor(request),
        None => Reply::Error(CommandError::InvalidArguments),
    }
}

fn parse(args: &str) -> Option<MotorRequest> {
    let mut args = args.split_whitespace();
    let node_text = args.next()?;
    let node = match node_text
        .strip_prefix("0x")
        .or_else(|| node_text.strip_prefix("0X"))
    {
        Some(hex) => u8::from_str_radix(hex, 16),
        None => node_text.parse(),
    }
    .ok()?;
    let node = NodeId::new(node).ok()?;
    let action = match (args.next()?, args.next(), args.next()) {
        ("start", None, None) => MotorAction::Start,
        ("status", None, None) => MotorAction::Status,
        ("enable", None, None) => MotorAction::Enable,
        ("disable", None, None) => MotorAction::Disable,
        ("mode", Some(mode), None) => MotorAction::Mode(mode.parse().ok()?),
        ("speed", None, None) => MotorAction::ReadSpeed,
        ("speed", Some(speed), None) => MotorAction::SetSpeed(speed.parse().ok()?),
        ("position", None, None) => MotorAction::ReadPosition,
        ("position", Some(kind @ ("abs" | "rel")), Some(value)) => MotorAction::SetPosition {
            value: value.parse().ok()?,
            relative: kind == "rel",
        },
        _ => return None,
    };
    if args.next().is_some() {
        return None;
    }
    Some(MotorRequest { node, action })
}

pub(in crate::runtime::shell) async fn execute(request: MotorRequest) -> Reply {
    let Some(canopen) = MOTOR_CANOPEN.try_get() else {
        return Reply::Error(CommandError::Unavailable("CAN1 synchronizing"));
    };
    let Some(drive) = YtchDrive::new(canopen, request.node) else {
        return Reply::Error(CommandError::Unavailable(
            "motor node ID conflicts with local CANopen node",
        ));
    };
    let result = match request.action {
        MotorAction::Start => drive.start().map(|()| Reply::text("NMT start queued")),
        MotorAction::Status => drive
            .status()
            .await
            .map(|value| Reply::formatted(format_args!("statusword=0x{value:04X}"))),
        MotorAction::Enable => drive.enable().await.map(|()| Reply::text("enabled")),
        MotorAction::Disable => drive
            .disable()
            .await
            .map(|()| Reply::text("disable written")),
        MotorAction::Mode(mode) => drive
            .set_mode(mode)
            .await
            .map(|()| Reply::text("mode written")),
        MotorAction::ReadSpeed => drive
            .speed()
            .await
            .map(|value| Reply::formatted(format_args!("speed={value}"))),
        MotorAction::SetSpeed(value) => drive
            .set_speed(value)
            .await
            .map(|()| Reply::text("speed written")),
        MotorAction::ReadPosition => drive
            .position()
            .await
            .map(|value| Reply::formatted(format_args!("position={value}"))),
        MotorAction::SetPosition { value, relative } => drive
            .set_position(value, relative)
            .await
            .map(|()| Reply::text("position acknowledged")),
    };
    result.unwrap_or_else(|error| {
        Reply::formatted(format_args!("motor {}: {error}", request.node.raw()))
    })
}
