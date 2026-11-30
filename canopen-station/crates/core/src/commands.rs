use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{extract::State, http::StatusCode, Json};
use canopen_rs::{
    datatypes::{DataType, Value},
    nmt::{self, NmtCommand, NmtState},
    sync::{self, SyncCounter},
    Address, NodeId,
};
use serde::{Deserialize, Serialize};
use socketcan::{tokio::CanSocket, CanFrame, Frame};
use station_protocol::{CommandDefinition, CommandKind, ProjectConfig};
use tokio::task::JoinHandle;

use crate::{diagnostics, serial_link, AppState};

pub(crate) type ApiError = (StatusCode, String);

struct PeriodicSync {
    task: JoinHandle<()>,
    period_ms: u32,
    overflow: u32,
    reason: Arc<Mutex<Option<String>>>,
}

#[derive(Default)]
pub struct Control {
    sync: Option<PeriodicSync>,
    pub(crate) link: Option<crate::can_link::Connection>,
}

impl Control {
    pub(crate) fn socket(&self) -> Result<Arc<CanSocket>, ApiError> {
        self.link
            .as_ref()
            .map(|link| link.socket.clone())
            .ok_or((StatusCode::SERVICE_UNAVAILABLE, "CAN 采集未连接".into()))
    }

    pub(crate) async fn disconnect(&mut self) {
        self.stop().await;
        if let Some(link) = self.link.take() {
            link.stop().await;
        }
    }

    pub async fn stop(&mut self) -> bool {
        if let Some(sync) = self.sync.take() {
            let active = !sync.task.is_finished();
            sync.task.abort();
            let _ = sync.task.await;
            return active;
        }
        false
    }

    fn syncing(&self) -> bool {
        self.sync
            .as_ref()
            .is_some_and(|sync| !sync.task.is_finished())
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if let Some(sync) = &self.sync {
            sync.task.abort();
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    id: String,
    revision: u64,
    #[serde(default)]
    confirmed: bool,
    #[serde(default)]
    node: Option<u8>,
    #[serde(default)]
    value_text: Option<String>,
}

#[derive(Serialize)]
pub struct Outcome {
    pub(crate) message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) raw: Option<Vec<u8>>,
}

fn outcome(message: impl Into<String>) -> Json<Outcome> {
    Json(Outcome {
        message: message.into(),
        raw: None,
    })
}

pub(crate) fn invalid(message: &str) -> ApiError {
    (StatusCode::UNPROCESSABLE_ENTITY, message.to_owned())
}

pub(crate) fn check_revision(state: &AppState, expected: u64) -> Result<(), ApiError> {
    let snapshot = state
        .snapshot
        .lock()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "无法读取采集状态".into()))?;
    if snapshot.revision != expected {
        return Err((
            StatusCode::CONFLICT,
            "CAN 接口或工程已切换，请重新确认".into(),
        ));
    }
    Ok(())
}

fn apply_runtime_inputs(
    command: &mut CommandDefinition,
    request: &Request,
) -> Result<(), ApiError> {
    if command.prompt_for_node {
        let node = request
            .node
            .ok_or_else(|| invalid("请提供运行时目标节点 ID"))?;
        if !(1..=127).contains(&node) {
            return Err(invalid("运行时目标节点 ID 必须在 1–127 之间"));
        }
        command.node = node;
    } else if request.node.is_some() {
        return Err(invalid("此指令不接受运行时节点 ID"));
    }
    if command.prompt_for_value {
        let value = request
            .value_text
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| invalid("请提供运行时 SDO 写入值"))?;
        command.value_text = value.to_owned();
    } else if request.value_text.is_some() {
        return Err(invalid("此指令不接受运行时写入值"));
    }
    Ok(())
}

pub async fn execute(
    State(state): State<AppState>,
    Json(request): Json<Request>,
) -> Result<Json<Outcome>, ApiError> {
    diagnostics::require_local(&state)?;
    let mut control = state.control.try_lock().map_err(|_| {
        (
            StatusCode::CONFLICT,
            "已有快捷指令在执行，请稍后再试".into(),
        )
    })?;
    let (project, mut command) = {
        let snapshot = state
            .snapshot
            .lock()
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "无法读取当前工程".into()))?;
        if snapshot.revision != request.revision {
            return Err((StatusCode::CONFLICT, "工程已切换，请重新选择指令".into()));
        }
        let project = snapshot
            .project
            .clone()
            .ok_or_else(|| invalid("请先加载工程"))?;
        let mut matches = project.commands.iter().filter(|item| item.id == request.id);
        let command = matches
            .next()
            .ok_or_else(|| invalid("工程中没有该指令"))?
            .clone();
        if matches.next().is_some() {
            return Err(invalid("工程中存在重复的指令 ID"));
        }
        (project, command)
    };
    apply_runtime_inputs(&mut command, &request)?;
    if (command.require_confirm || command.kind != CommandKind::SdoRead) && !request.confirmed {
        return Err((
            StatusCode::PRECONDITION_FAILED,
            "请确认目标和指令内容后再执行".into(),
        ));
    }
    if command.kind == CommandKind::Sequence {
        return execute_sequence(&state, &mut control, &project, &command).await;
    }
    execute_one(&state, &mut control, &project, &command).await
}

async fn execute_sequence(
    state: &AppState,
    control: &mut Control,
    project: &ProjectConfig,
    command: &CommandDefinition,
) -> Result<Json<Outcome>, ApiError> {
    if !(2..=32).contains(&command.steps.len()) {
        return Err(invalid("组合指令需要 2–32 个步骤"));
    }
    let mut completed = Vec::with_capacity(command.steps.len());
    for (index, step_id) in command.steps.iter().enumerate() {
        let mut matches = project.commands.iter().filter(|item| item.id == *step_id);
        let step = matches
            .next()
            .ok_or_else(|| invalid("组合指令引用了不存在的指令"))?;
        if matches.next().is_some() {
            return Err(invalid("组合指令引用了重复的指令 ID"));
        }
        if matches!(
            step.kind,
            CommandKind::Sequence | CommandKind::UartText | CommandKind::UartHex
        ) {
            return Err(invalid("组合指令只能包含单条 CAN 指令"));
        }
        match execute_one(state, control, project, step).await {
            Ok(result) => {
                let raw = result
                    .0
                    .raw
                    .map(|bytes| {
                        bytes
                            .iter()
                            .map(|byte| format!("{byte:02X}"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .map(|bytes| format!(" · {bytes}"))
                    .unwrap_or_default();
                completed.push(format!(
                    "{}. {}：{}{raw}",
                    index + 1,
                    step.label,
                    result.0.message
                ));
            }
            Err((status, message)) => {
                let prior = if completed.is_empty() {
                    "没有步骤完成".to_owned()
                } else {
                    format!(
                        "前 {} 步已执行且不会自动回滚：\n{}",
                        completed.len(),
                        completed.join("\n")
                    )
                };
                return Err((
                    status,
                    format!(
                        "组合指令「{}」第 {} 步「{}」失败；{prior}\n原因：{message}",
                        command.label,
                        index + 1,
                        step.label
                    ),
                ));
            }
        }
    }
    Ok(outcome(format!(
        "组合指令「{}」完成：\n{}",
        command.label,
        completed.join("\n")
    )))
}

async fn execute_one(
    state: &AppState,
    control: &mut Control,
    project: &ProjectConfig,
    command: &CommandDefinition,
) -> Result<Json<Outcome>, ApiError> {
    if command.node == 0
        && matches!(
            command.kind,
            CommandKind::SdoRead | CommandKind::SdoWrite | CommandKind::Nmt | CommandKind::RpdoSend
        )
    {
        return Err(invalid("请在模板的快捷指令中指定目标节点 ID（1–127）"));
    }
    let target = || diagnostics::validate_node(command.node);
    tracing::info!(id = %command.id, kind = ?command.kind, "执行快捷指令");
    // UART 指令走串口，与 CAN 连接状态无关，必须在 `control.socket()` 之前处理。
    if matches!(command.kind, CommandKind::UartText | CommandKind::UartHex) {
        let bytes = uart_payload(&command)?;
        let sent = serial_link::send(&state.serial, bytes)
            .await
            .map_err(|message| (StatusCode::BAD_GATEWAY, message))?;
        tracing::info!(id = %command.id, bytes = sent, "UART 指令已发送");
        return Ok(outcome(format!("UART 已发送 {sent} 字节")));
    }

    let address = Address::new(command.index, command.subindex);
    let socket = control.socket()?;
    match command.kind {
        CommandKind::SdoRead => {
            let node = target()?;
            let raw = diagnostics::exchange(&socket, &state.monitor, node, address).await?;
            let value = object_type(&project, node, &command)
                .and_then(|kind| Value::decode_le(kind, &raw).ok())
                .map(|value| format!(" · {}", diagnostics::display_value(&value)))
                .unwrap_or_default();
            Ok(Json(Outcome {
                message: format!(
                    "节点 0x{:02X} · 0x{:04X}:{:02X} · 设备已应答{value}",
                    node.raw(),
                    address.index,
                    address.subindex
                ),
                raw: Some(raw),
            }))
        }
        CommandKind::SdoWrite => {
            let node = target()?;
            let value = diagnostics::write_value(
                &command.value_text,
                object_type(&project, node, &command),
            )?;
            diagnostics::write_expedited(&state, &socket, node, address, &value).await?;
            Ok(outcome(format!(
                "节点 0x{:02X} · 0x{:04X}:{:02X} · 设备已确认写入",
                node.raw(),
                address.index,
                address.subindex
            )))
        }
        CommandKind::Nmt => nmt_command(&state, &socket, target()?, command.nmt_command).await,
        CommandKind::RpdoSend => {
            crate::rpdo::send_shortcut(
                &state,
                &socket,
                target()?,
                command.pdo_number,
                &command.field_values,
            )
            .await
        }
        CommandKind::SyncOnce => sync_once(control, &socket).await,
        CommandKind::SyncStart => {
            start_sync(
                state,
                control,
                socket,
                command.sync_period_ms,
                command.sync_overflow,
            )
            .await
        }
        CommandKind::SyncStop => Ok(stop_sync(control).await),
        CommandKind::Sequence => Err(invalid("组合指令不能作为单条 CAN 指令执行")),
        _ => Err((StatusCode::NOT_IMPLEMENTED, "该指令类型暂未接入".into())),
    }
}

pub(crate) async fn send(socket: &Arc<CanSocket>, id: u32, payload: &[u8]) -> Result<(), ApiError> {
    let frame = CanFrame::from_raw_id(id, payload).ok_or_else(|| invalid("无效的 CAN 发送帧"))?;
    tokio::time::timeout(Duration::from_secs(1), socket.write_frame(frame))
        .await
        .map_err(|_| (StatusCode::GATEWAY_TIMEOUT, "CAN 发送超时".into()))?
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("CAN 发送失败：{error}")))
}

async fn send_sync(socket: &Arc<CanSocket>, counter: &mut SyncCounter) -> Result<(), ApiError> {
    match counter.advance() {
        Some(value) => send(socket, 0x80, &sync::encode_counter(value)).await,
        None => send(socket, 0x80, &[]).await,
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum SyncAction {
    Once,
    Start { period_ms: u32, overflow: u32 },
    Stop,
}

#[derive(Deserialize)]
pub struct SyncRequest {
    revision: u64,
    #[serde(default)]
    confirmed: bool,
    #[serde(flatten)]
    action: SyncAction,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    running: bool,
    period_ms: Option<u32>,
    overflow: Option<u32>,
    reason: Option<String>,
}

pub async fn sync_status(State(state): State<AppState>) -> Result<Json<SyncStatus>, ApiError> {
    let control = state
        .control
        .try_lock()
        .map_err(|_| (StatusCode::CONFLICT, "有 CAN 操作正在执行".into()))?;
    let sync = control.sync.as_ref();
    Ok(Json(SyncStatus {
        running: control.syncing(),
        period_ms: sync.map(|sync| sync.period_ms),
        overflow: sync.map(|sync| sync.overflow),
        reason: sync.and_then(|sync| sync.reason.lock().ok().and_then(|reason| reason.clone())),
    }))
}

pub async fn execute_sync(
    State(state): State<AppState>,
    Json(request): Json<SyncRequest>,
) -> Result<Json<Outcome>, ApiError> {
    diagnostics::require_local(&state)?;
    if !request.confirmed {
        return Err((StatusCode::PRECONDITION_FAILED, "请确认 SYNC 操作".into()));
    }
    let mut control = state
        .control
        .try_lock()
        .map_err(|_| (StatusCode::CONFLICT, "有 CAN 操作正在执行".into()))?;
    check_revision(&state, request.revision)?;
    match request.action {
        SyncAction::Stop => Ok(stop_sync(&mut control).await),
        SyncAction::Once => sync_once(&control, &control.socket()?).await,
        SyncAction::Start {
            period_ms,
            overflow,
        } => {
            if !(1..=60_000).contains(&period_ms) {
                return Err(invalid("SYNC 周期需为 1–60000 ms"));
            }
            let socket = control.socket()?;
            start_sync(&state, &mut control, socket, period_ms, overflow).await
        }
    }
}

async fn sync_once(control: &Control, socket: &Arc<CanSocket>) -> Result<Json<Outcome>, ApiError> {
    if control.syncing() {
        return Err(invalid("请先停止周期 SYNC"));
    }
    send(socket, 0x80, &[]).await?;
    tracing::info!("单次 SYNC 已发送");
    Ok(outcome("SYNC 已发送（无设备应答）"))
}

async fn start_sync(
    state: &AppState,
    control: &mut Control,
    socket: Arc<CanSocket>,
    period_ms: u32,
    overflow: u32,
) -> Result<Json<Outcome>, ApiError> {
    if control.syncing() {
        return Err(invalid("周期 SYNC 已运行"));
    }
    if period_ms == 0 {
        return Err(invalid("SYNC 周期必须大于 0"));
    }
    let period = Duration::from_millis(u64::from(period_ms));
    let mut counter = u8::try_from(overflow)
        .ok()
        .and_then(|value| SyncCounter::new(value).ok())
        .ok_or_else(|| invalid("SYNC 计数上限必须为 0 或 2–240"))?;
    let mut external = state
        .monitor
        .lock()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "诊断状态不可用".into()))?
        .external_sync
        .subscribe();
    let recent = |last: Instant| last.elapsed() < (period * 2).max(Duration::from_secs(1));
    if external.borrow_and_update().is_some_and(recent) {
        return Err(invalid("总线上近期已收到其他 SYNC，请确认生产者"));
    }
    tokio::select! {
        biased;
        _ = external.changed() => return Err(invalid("检测到其他 SYNC 生产者")),
        result = send_sync(&socket, &mut counter) => result?,
    }

    let reason = Arc::new(Mutex::new(None));
    let ended = reason.clone();
    let task = tokio::spawn(async move {
        let mut timer = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let message = loop {
            tokio::select! {
                biased;
                received = external.changed() => break match received {
                    Ok(()) => "检测到其他 SYNC 生产者，周期 SYNC 已停止".into(),
                    Err(_) => "诊断状态已关闭，周期 SYNC 已停止".into(),
                },
                result = async { timer.tick().await; send_sync(&socket, &mut counter).await } => {
                    if let Err((_, message)) = result { break format!("周期 SYNC 发送失败：{message}"); }
                }
            }
        };
        tracing::warn!(%message, "周期 SYNC 已停止");
        if let Ok(mut reason) = ended.lock() {
            *reason = Some(message);
        }
    });
    control.sync = Some(PeriodicSync {
        task,
        period_ms,
        overflow,
        reason,
    });
    tracing::info!(period_ms, overflow, "周期 SYNC 已启动");
    Ok(outcome(format!("周期 SYNC 已启动 · {period_ms} ms")))
}

async fn stop_sync(control: &mut Control) -> Json<Outcome> {
    if control.stop().await {
        tracing::info!("周期 SYNC 已停止");
        outcome("周期 SYNC 已停止")
    } else {
        outcome("当前无周期 SYNC")
    }
}

#[derive(Deserialize)]
pub struct NmtRequest {
    node: u8,
    command: i32,
    revision: u64,
    #[serde(default)]
    confirmed: bool,
}

pub async fn execute_nmt(
    State(state): State<AppState>,
    Json(request): Json<NmtRequest>,
) -> Result<Json<Outcome>, ApiError> {
    if !state.args.listen.ip().is_loopback() {
        return Err((StatusCode::FORBIDDEN, "请通过本机监听地址发送 NMT".into()));
    }
    if !request.confirmed {
        return Err((
            StatusCode::PRECONDITION_FAILED,
            "请先确认目标节点和 NMT 操作".into(),
        ));
    }
    let control = state
        .control
        .try_lock()
        .map_err(|_| (StatusCode::CONFLICT, "有 CAN 操作正在执行".into()))?;
    check_revision(&state, request.revision)?;
    let node = diagnostics::validate_node(request.node)?;
    tracing::info!(node = node.raw(), command = request.command, "发送 NMT");
    let socket = control.socket()?;
    nmt_command(&state, &socket, node, request.command).await
}

async fn nmt_command(
    state: &AppState,
    socket: &Arc<CanSocket>,
    node: NodeId,
    code: i32,
) -> Result<Json<Outcome>, ApiError> {
    let command = u8::try_from(code)
        .ok()
        .and_then(|value| NmtCommand::from_byte(value).ok())
        .ok_or_else(|| invalid("NMT 命令需为 1、2、128、129 或 130"))?;
    let expected = match command {
        NmtCommand::StartRemoteNode => NmtState::Operational,
        NmtCommand::StopRemoteNode => NmtState::Stopped,
        NmtCommand::EnterPreOperational => NmtState::PreOperational,
        NmtCommand::ResetNode | NmtCommand::ResetCommunication => NmtState::Initialising,
    };
    let sent = Instant::now();
    send(socket, 0, &nmt::encode_command(command, node)).await?;
    while sent.elapsed() < Duration::from_secs(2) {
        if diagnostics::observed_since(state, node.raw(), expected, sent) {
            return Ok(outcome(format!(
                "节点 0x{:02X} · 心跳已确认{}",
                node.raw(),
                diagnostics::nmt_label(expected)
            )));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Ok(outcome(format!(
        "节点 0x{:02X} · NMT 已发送，2 秒内未收到目标状态心跳",
        node.raw()
    )))
}

/// UART 指令载荷。HEX 允许空格或逗号分隔；文本按 UTF-8 编码，
/// `appendNewline` 为真时补一个换行；HEX 指令不补。
fn uart_payload(command: &CommandDefinition) -> Result<Vec<u8>, ApiError> {
    match command.kind {
        CommandKind::UartText => {
            if command.payload.is_empty() {
                return Err(invalid("UART 文本不能为空"));
            }
            let mut bytes = command.payload.clone().into_bytes();
            if command.append_newline {
                bytes.push(b'\n');
            }
            Ok(bytes)
        }
        CommandKind::UartHex => {
            let compact: String = command
                .payload
                .chars()
                .filter(|ch| !ch.is_ascii_whitespace() && *ch != ',')
                .collect();
            if compact.is_empty() {
                return Err(invalid("HEX 数据不能为空"));
            }
            if !compact.len().is_multiple_of(2) {
                return Err(invalid("HEX 数据需为偶数个十六进制字符，例如 AA 55 01"));
            }
            let bytes = compact
                .as_bytes()
                .chunks(2)
                .map(|pair| {
                    let text = std::str::from_utf8(pair)
                        .map_err(|_| invalid("HEX 数据含非 ASCII 字符"))?;
                    u8::from_str_radix(text, 16).map_err(|_| invalid("HEX 数据含非法字符"))
                })
                .collect::<Result<Vec<u8>, ApiError>>()?;
            Ok(bytes)
        }
        _ => Err(invalid("不是 UART 指令")),
    }
}

fn object_type(
    project: &ProjectConfig,
    node: NodeId,
    command: &CommandDefinition,
) -> Option<DataType> {
    let mut types = project
        .signals
        .iter()
        .filter(|signal| {
            signal.source.is_canopen()
                && signal.address.node == node.raw()
                && signal.address.index == command.index
                && signal.address.subindex == command.subindex
        })
        .filter_map(|signal| DataType::from_index(signal.data_type));
    let first = types.next()?;
    types.all(|kind| kind == first).then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uart(kind: CommandKind, payload: &str, append_newline: bool) -> CommandDefinition {
        CommandDefinition {
            kind,
            payload: payload.into(),
            append_newline,
            ..Default::default()
        }
    }

    #[test]
    fn hex_accepts_spaces_and_commas() {
        let bytes = uart_payload(&uart(CommandKind::UartHex, "AA 55,01", false)).unwrap();
        assert_eq!(bytes, vec![0xAA, 0x55, 0x01]);
    }

    #[test]
    fn hex_rejects_odd_length_and_bad_chars() {
        assert!(uart_payload(&uart(CommandKind::UartHex, "AA 5", false)).is_err());
        assert!(uart_payload(&uart(CommandKind::UartHex, "AA ZZ", false)).is_err());
        assert!(uart_payload(&uart(CommandKind::UartHex, "  ", false)).is_err());
    }

    #[test]
    fn text_appends_newline_only_when_requested() {
        assert_eq!(
            uart_payload(&uart(CommandKind::UartText, "speed", true))
                .unwrap()
                .as_slice(),
            b"speed\n".as_slice()
        );
        assert_eq!(
            uart_payload(&uart(CommandKind::UartText, "speed", false))
                .unwrap()
                .as_slice(),
            b"speed".as_slice()
        );
        assert!(uart_payload(&uart(CommandKind::UartText, "", true)).is_err());
    }

    #[test]
    fn non_uart_kind_is_rejected() {
        assert!(uart_payload(&uart(CommandKind::SdoRead, "x", false)).is_err());
    }

    #[test]
    fn runtime_inputs_override_only_enabled_parameters() {
        let mut command = CommandDefinition {
            kind: CommandKind::SdoWrite,
            prompt_for_node: true,
            prompt_for_value: true,
            ..Default::default()
        };
        let request = Request {
            id: "speed".into(),
            revision: 1,
            confirmed: true,
            node: Some(16),
            value_text: Some(" 150 ".into()),
        };

        apply_runtime_inputs(&mut command, &request).unwrap();
        assert_eq!(command.node, 16);
        assert_eq!(command.value_text, "150");
    }

    #[test]
    fn runtime_inputs_require_a_valid_node_and_nonempty_value() {
        for node in [None, Some(0), Some(128)] {
            let mut command = CommandDefinition {
                prompt_for_node: true,
                prompt_for_value: true,
                ..Default::default()
            };
            let request = Request {
                id: "speed".into(),
                revision: 1,
                confirmed: true,
                node,
                value_text: Some("150".into()),
            };
            assert!(apply_runtime_inputs(&mut command, &request).is_err());
        }

        let mut command = CommandDefinition {
            prompt_for_value: true,
            ..Default::default()
        };
        let request = Request {
            id: "speed".into(),
            revision: 1,
            confirmed: true,
            node: None,
            value_text: Some("  ".into()),
        };
        assert!(apply_runtime_inputs(&mut command, &request).is_err());
    }

    #[test]
    fn runtime_inputs_are_rejected_when_not_enabled() {
        let mut command = CommandDefinition::default();
        let request = Request {
            id: "read".into(),
            revision: 1,
            confirmed: false,
            node: Some(16),
            value_text: None,
        };
        assert!(apply_runtime_inputs(&mut command, &request).is_err());
    }

    #[test]
    fn command_request_accepts_runtime_parameter_fields() {
        let request: Request =
            serde_json::from_str(r#"{"id":"speed","revision":1,"node":16,"valueText":"150"}"#)
                .unwrap();
        assert_eq!(request.node, Some(16));
        assert_eq!(request.value_text.as_deref(), Some("150"));
        assert!(!request.confirmed);
    }
}
