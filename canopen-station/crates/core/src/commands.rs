use std::{
    sync::Arc,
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
use station_protocol::{codec::pack_fields, CommandDefinition, CommandKind, ProjectConfig};
use tokio::task::JoinHandle;

use crate::{diagnostics, serial_link, AppState};

type ApiError = (StatusCode, String);

#[derive(Default)]
pub struct Control {
    sync: Option<JoinHandle<()>>,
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
        if let Some(task) = self.sync.take() {
            let active = !task.is_finished();
            task.abort();
            let _ = task.await;
            return active;
        }
        false
    }

    fn syncing(&self) -> bool {
        self.sync.as_ref().is_some_and(|task| !task.is_finished())
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if let Some(task) = &self.sync {
            task.abort();
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    id: String,
    revision: u64,
    selected_node: Option<u8>,
    #[serde(default)]
    confirmed: bool,
}

#[derive(Serialize)]
pub struct Outcome {
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw: Option<Vec<u8>>,
}

fn outcome(message: impl Into<String>) -> Json<Outcome> {
    Json(Outcome {
        message: message.into(),
        raw: None,
    })
}

fn invalid(message: &str) -> ApiError {
    (StatusCode::UNPROCESSABLE_ENTITY, message.to_owned())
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
    let (project, command) = {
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
    if (command.require_confirm || command.kind != CommandKind::SdoRead) && !request.confirmed {
        return Err((
            StatusCode::PRECONDITION_FAILED,
            "请确认目标和指令内容后再执行".into(),
        ));
    }
    let target = || {
        diagnostics::validate_node(if command.node == 0 {
            request.selected_node.unwrap_or(0)
        } else {
            command.node
        })
    };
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
        CommandKind::RpdoSend => send_rpdo(&state, &socket, target()?, &command).await,
        CommandKind::SyncOnce => {
            if control.syncing() {
                return Err(invalid("请先停止周期 SYNC"));
            }
            send(&socket, 0x80, &[]).await?;
            Ok(outcome("SYNC 已发送（无设备应答）"))
        }
        CommandKind::SyncStart => {
            if control.syncing() {
                return Err(invalid("周期 SYNC 已运行"));
            }
            if command.sync_period_ms == 0 {
                return Err(invalid("SYNC 周期必须大于 0"));
            }
            let period = Duration::from_millis(u64::from(command.sync_period_ms));
            let mut counter = u8::try_from(command.sync_overflow)
                .ok()
                .and_then(|value| SyncCounter::new(value).ok())
                .ok_or_else(|| invalid("SYNC 计数上限必须为 0 或 2–240"))?;
            send_sync(&socket, &mut counter).await?;
            control.sync = Some(tokio::spawn(async move {
                let mut timer =
                    tokio::time::interval_at(tokio::time::Instant::now() + period, period);
                timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    timer.tick().await;
                    if let Err((_, message)) = send_sync(&socket, &mut counter).await {
                        tracing::warn!(%message, "周期 SYNC 停止");
                        break;
                    }
                }
            }));
            Ok(outcome(format!(
                "周期 SYNC 已启动 · {} ms",
                command.sync_period_ms
            )))
        }
        CommandKind::SyncStop => Ok(outcome(if control.stop().await {
            "周期 SYNC 已停止"
        } else {
            "当前无周期 SYNC"
        })),
        _ => Err((StatusCode::NOT_IMPLEMENTED, "该指令类型暂未接入".into())),
    }
}

async fn send(socket: &Arc<CanSocket>, id: u32, payload: &[u8]) -> Result<(), ApiError> {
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
    let revision = state
        .snapshot
        .lock()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "无法读取采集状态".into()))?
        .revision;
    if revision != request.revision {
        return Err((
            StatusCode::CONFLICT,
            "CAN 接口或工程已切换，请重新确认".into(),
        ));
    }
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

async fn send_rpdo(
    state: &AppState,
    socket: &Arc<CanSocket>,
    node: NodeId,
    command: &CommandDefinition,
) -> Result<Json<Outcome>, ApiError> {
    let number = command
        .pdo_number
        .checked_add(1)
        .and_then(|number| u8::try_from(number).ok())
        .filter(|number| (1..=4).contains(number))
        .ok_or_else(|| invalid("请选择 RPDO1–4"))?;
    if !diagnostics::operational(state, node.raw()) {
        return Err(invalid("RPDO 需要节点处于运行状态，并且心跳有效"));
    }
    let mapping = diagnostics::pdo_mapping(state, socket, node, number, true).await?;
    if mapping.raw_cob_id & 0xbfff_f800 != 0
        || mapping.raw_cob_id & 0x7ff == 0
        || mapping.fields.is_empty()
    {
        return Err(invalid("RPDO 映射为空、被禁用或不是标准帧"));
    }
    let values: Vec<u64> = command
        .field_values
        .iter()
        .map(|value| {
            let value = value.trim();
            match value
                .strip_prefix("0x")
                .or_else(|| value.strip_prefix("0X"))
            {
                Some(hex) => u64::from_str_radix(hex, 16),
                None => value.parse(),
            }
            .map_err(|_| invalid("RPDO 字段值需为非负整数"))
        })
        .collect::<Result<_, _>>()?;
    let fields: Vec<_> = mapping
        .fields
        .iter()
        .map(|field| (u32::from(field.offset), u32::from(field.bits)))
        .collect();
    let len = fields
        .iter()
        .map(|(offset, bits)| offset + bits)
        .max()
        .unwrap_or(0)
        .div_ceil(8) as usize;
    let payload = pack_fields(&fields, &values, len)
        .ok_or_else(|| invalid("字段数量或位宽与 RPDO 映射不符"))?;
    if !diagnostics::operational(state, node.raw()) {
        return Err(invalid("节点已退出运行状态或心跳超时"));
    }
    let id = mapping.raw_cob_id & 0x7ff;
    send(socket, id, &payload).await?;
    Ok(Json(Outcome {
        message: format!(
            "节点 0x{:02X} · RPDO{number} 已发送 · COB-ID 0x{id:03X}",
            node.raw()
        ),
        raw: Some(payload),
    }))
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
}
