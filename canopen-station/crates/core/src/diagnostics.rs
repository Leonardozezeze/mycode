use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{extract::State, http::StatusCode, Json};
use canopen_rs::{
    datatypes::{ByteString, DataType, Value},
    emcy::EmergencyMessage,
    nmt::{decode_heartbeat, NmtState},
    sdo::{self, SdoPayload},
    Address, NodeId,
};
use serde::{Deserialize, Serialize};
use socketcan::{tokio::CanSocket, CanFrame, Frame};
use tokio::sync::{oneshot, watch};
use tracing::info;

use crate::{
    now_ms,
    pdo_monitor::{self, MappingResponse},
    AppState,
};

#[derive(Clone, Copy)]
struct Heartbeat {
    state: NmtState,
    received: Instant,
    generation: u64,
    /// 实测心跳周期。首次心跳还没有第二个样本，为 `None`。
    period_ms: Option<u64>,
}

/// `node_info` 读到的身份，供模板设备状态比对。
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Identity {
    pub vendor_id: Option<u32>,
    pub product_code: Option<u32>,
}

#[derive(Clone, Copy)]
pub(crate) struct Presence {
    pub state: NmtState,
    pub generation: u64,
    pub online: bool,
    pub period_ms: Option<u64>,
    pub identity: Option<Identity>,
}

#[derive(Default)]
pub struct Monitor {
    heartbeats: BTreeMap<u8, Heartbeat>,
    emergencies: VecDeque<Emergency>,
    bootups: BTreeMap<u8, Instant>,
    pending: BTreeMap<u8, Pending>,
    identities: BTreeMap<u8, Identity>,
    pub(crate) external_sync: watch::Sender<Option<Instant>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// 上传请求的第一次应答：expedited 或 segmented initiate。
    UploadInitiate,
    /// 分段上传的数据段请求：应答的 command 高三位为 000。
    UploadSegment,
    /// expedited 下载：应答 0x60。
    Download,
}

struct Pending {
    address: Address,
    reply: Option<oneshot::Sender<SdoPayload>>,
    stage: Stage,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Emergency {
    node: u8,
    time_ms: u64,
    code: u16,
    register: u8,
    vendor: [u8; 5],
}

impl Monitor {
    fn generation(&self, node: u8) -> Option<u64> {
        self.heartbeats.get(&node).map(|beat| beat.generation)
    }

    fn record_identity(&mut self, node: u8, generation: Option<u64>, identity: Identity) -> bool {
        if self.generation(node) != generation {
            return false;
        }
        self.identities.insert(node, identity);
        true
    }

    pub(crate) fn presence(&self, node: u8, timeout: Duration) -> Option<Presence> {
        let beat = self.heartbeats.get(&node)?;
        Some(Presence {
            state: beat.state,
            generation: beat.generation,
            online: beat.received.elapsed() < timeout,
            period_ms: beat.period_ms,
            identity: self.identities.get(&node).copied(),
        })
    }

    pub fn receive(&mut self, id: u32, data: &[u8], heartbeat_timeout: Duration) {
        match id {
            0x080 if data.len() <= 1 => {
                self.external_sync.send_replace(Some(Instant::now()));
            }
            0x701..=0x77f => {
                if let Ok(bytes) = <&[u8; 1]>::try_from(data) {
                    if bytes[0] & 0x80 == 0 {
                        if let Ok(state) = decode_heartbeat(bytes) {
                            let node = (id - 0x700) as u8;
                            let received = Instant::now();
                            if state == NmtState::Initialising {
                                self.bootups.insert(node, received);
                            }
                            let previous = self.heartbeats.get(&node).copied();
                            let continued = state != NmtState::Initialising
                                && previous.is_some_and(|beat| {
                                    received.saturating_duration_since(beat.received)
                                        < heartbeat_timeout
                                });
                            let generation =
                                previous.map_or(1, |beat| beat.generation + u64::from(!continued));
                            if !continued {
                                self.identities.remove(&node);
                            }
                            let period_ms =
                                measure_period(previous.filter(|_| continued), received, state);
                            self.heartbeats.insert(
                                node,
                                Heartbeat {
                                    state,
                                    received,
                                    generation,
                                    period_ms,
                                },
                            );
                        }
                    }
                }
            }
            0x081..=0x0ff => {
                if let Ok(emcy) = EmergencyMessage::decode(data) {
                    if self.emergencies.len() == 100 {
                        self.emergencies.pop_front();
                    }
                    self.emergencies.push_back(Emergency {
                        node: (id - 0x80) as u8,
                        time_ms: now_ms(),
                        code: emcy.error_code,
                        register: emcy.error_register.0,
                        vendor: emcy.vendor_specific,
                    });
                }
            }
            0x581..=0x5ff => {
                let node = (id - 0x580) as u8;
                let Ok(frame) = <SdoPayload>::try_from(data) else {
                    return;
                };
                let address = Address::new(u16::from_le_bytes([frame[1], frame[2]]), frame[3]);
                if self.pending.get(&node).is_some_and(|request| {
                    if frame[0] == 0x80 {
                        return request.address == address;
                    }
                    match request.stage {
                        // 数据段应答里不带索引，只按 command 的类别匹配。
                        Stage::UploadSegment => frame[0] & 0xe0 == 0,
                        Stage::UploadInitiate => {
                            request.address == address && frame[0] & 0xe0 == 0x40
                        }
                        Stage::Download => request.address == address && frame[0] == 0x60,
                    }
                }) {
                    if let Some(reply) = self
                        .pending
                        .get_mut(&node)
                        .and_then(|request| request.reply.take())
                    {
                        let _ = reply.send(frame);
                    }
                }
            }
            _ => {}
        }
    }
}

struct PendingGuard {
    monitor: Arc<Mutex<Monitor>>,
    node: u8,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        if let Ok(mut monitor) = self.monitor.lock() {
            monitor.pending.remove(&self.node);
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    node: u8,
    generation: u64,
    state: &'static str,
    online: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    vendor_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    product_code: Option<u32>,
    /// 实测心跳周期；设备刚上线或没收到第二个心跳时为 `null`。
    period_ms: Option<u64>,
    /// 人工备注，保存在 --notes-file 里。
    note: Option<String>,
}

/// 相邻两次心跳的间隔就是 0x1017 配置出来的周期。
/// 取 3:1 平滑，避免几毫秒的调度抖动让页面上的数值乱跳；
/// 启动帧之后重新测；间隔超过 10 秒视为断线/重启，沿用上一次的值。
fn measure_period(previous: Option<Heartbeat>, received: Instant, state: NmtState) -> Option<u64> {
    if state == NmtState::Initialising {
        return None;
    }
    let delta = previous.and_then(|prev| {
        let delta = received
            .saturating_duration_since(prev.received)
            .as_millis() as u64;
        (delta > 0 && delta <= 10_000).then_some(delta)
    });
    match (delta, previous.and_then(|prev| prev.period_ms)) {
        (Some(delta), Some(old)) => Some((old * 3 + delta) / 4),
        (Some(delta), None) => Some(delta),
        (None, old) => old,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Network {
    interface: Option<String>,
    nodes: Vec<Node>,
    emergencies: Vec<Emergency>,
    heartbeat_timeout_ms: u64,
}

pub async fn network(State(state): State<AppState>) -> Result<Json<Network>, StatusCode> {
    let monitor = state
        .monitor
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let interface = state
        .snapshot
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .interface
        .clone();
    let timeout = state.args.heartbeat_timeout_ms;
    let now = Instant::now();
    let nodes = monitor
        .heartbeats
        .iter()
        .map(|(&node, beat)| {
            let age_ms = now.saturating_duration_since(beat.received).as_millis() as u64;
            let identity = monitor.identities.get(&node).copied().unwrap_or_default();
            Node {
                node,
                generation: beat.generation,
                state: nmt_label(beat.state),
                online: age_ms < timeout,
                vendor_id: identity.vendor_id,
                product_code: identity.product_code,
                period_ms: beat.period_ms,
                note: state.notes.get(node),
            }
        })
        .collect();
    Ok(Json(Network {
        interface,
        nodes,
        emergencies: monitor.emergencies.iter().rev().cloned().collect(),
        heartbeat_timeout_ms: timeout,
    }))
}

pub(crate) fn nmt_label(state: NmtState) -> &'static str {
    match state {
        NmtState::Initialising => "启动",
        NmtState::Stopped => "停止",
        NmtState::Operational => "运行",
        NmtState::PreOperational => "预运行",
    }
}

type ApiError = (StatusCode, String);

/// 调用方持有 CAN 控制锁，防止接口在检查与操作之间切换。
pub(crate) fn online_node(
    state: &AppState,
    node: u8,
    expected_interface: Option<&str>,
    expected_generation: Option<u64>,
) -> Result<(String, Presence), ApiError> {
    validate_node(node)?;
    let interface = state
        .snapshot
        .lock()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "采集状态不可用".into()))?
        .interface
        .clone()
        .ok_or((StatusCode::CONFLICT, "请先连接 CAN 接口".into()))?;
    if expected_interface.is_some_and(|expected| expected != interface) {
        return Err((
            StatusCode::CONFLICT,
            "CAN 接口已切换，请重新选择节点".into(),
        ));
    }
    let timeout = Duration::from_millis(state.args.heartbeat_timeout_ms);
    let presence = state
        .monitor
        .lock()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "诊断状态不可用".into()))?
        .presence(node, timeout)
        .filter(|presence| presence.online)
        .ok_or((
            StatusCode::CONFLICT,
            format!("当前总线未检测到在线节点 0x{node:02X}"),
        ))?;
    if expected_generation.is_some_and(|expected| expected != presence.generation) {
        return Err((
            StatusCode::CONFLICT,
            "节点已重启或重新上线，请重新选择节点".into(),
        ));
    }
    Ok((interface, presence))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadRequest {
    node: u8,
    index: u16,
    #[serde(default)]
    subindex: u8,
    data_type: Option<u16>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadResult {
    raw: Vec<u8>,
    value: Option<String>,
}

pub(crate) async fn exchange(
    socket: &CanSocket,
    monitor: &Arc<Mutex<Monitor>>,
    node: NodeId,
    address: Address,
) -> Result<Vec<u8>, ApiError> {
    let frame = exchange_frame(
        socket,
        monitor,
        node,
        address,
        sdo::encode_upload_request(address),
        Stage::UploadInitiate,
    )
    .await?;
    match sdo::decode_upload_expedited_response(&frame, DataType::OctetString) {
        Ok((_, Value::OctetString(bytes))) => Ok(bytes.as_bytes().to_vec()),
        _ => Err((
            StatusCode::BAD_GATEWAY,
            "需要带长度的 expedited SDO 应答（1–4 字节）".into(),
        )),
    }
}

/// 读取任意长度的对象：expedited（1–4 字节）直接返回，否则继续分段上传。
/// 设备名称 0x1008 这类字符串对象通常走分段。
pub(crate) async fn read_object(
    socket: &CanSocket,
    monitor: &Arc<Mutex<Monitor>>,
    node: NodeId,
    address: Address,
) -> Result<Vec<u8>, ApiError> {
    let frame = exchange_frame(
        socket,
        monitor,
        node,
        address,
        sdo::encode_upload_request(address),
        Stage::UploadInitiate,
    )
    .await?;
    if frame[0] & 0xe0 != 0x40 {
        return Err((StatusCode::BAD_GATEWAY, "设备没有返回上传应答".into()));
    }
    if frame[0] & 0x02 != 0 {
        return match sdo::decode_upload_expedited_response(&frame, DataType::OctetString) {
            Ok((_, Value::OctetString(bytes))) => Ok(bytes.as_bytes().to_vec()),
            _ => Err((StatusCode::BAD_GATEWAY, "expedited 应答无法解码".into())),
        };
    }
    // 0x41 表示带长度；0x40 是合法的“分段上传但不声明长度”，照样继续读。
    if frame[0] & 0x01 != 0 {
        let (_, size) = sdo::decode_upload_initiate_segmented_response(&frame)
            .map_err(|_| (StatusCode::BAD_GATEWAY, "无法解析分段上传应答".into()))?;
        if size as usize > MAX_SEGMENTED_BYTES {
            return Err((
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("对象长度 {size} 字节超出读取上限"),
            ));
        }
    }
    let mut reader = sdo::SegmentReader::<MAX_SEGMENTED_BYTES>::new();
    let mut toggle = false;
    // 每个数据段最多 7 字节；留足余量，超过就是设备没按协议结束。
    for _ in 0..64 {
        let frame = exchange_frame(
            socket,
            monitor,
            node,
            address,
            sdo::encode_upload_segment_request(toggle),
            Stage::UploadSegment,
        )
        .await?;
        let segment = sdo::decode_data_segment(&frame)
            .map_err(|_| (StatusCode::BAD_GATEWAY, "分段数据无效".into()))?;
        reader
            .push(&segment)
            .map_err(|_| (StatusCode::BAD_GATEWAY, "分段数据重组失败".into()))?;
        toggle = !toggle;
        if reader.is_done() {
            return Ok(reader.data().to_vec());
        }
    }
    Err((StatusCode::BAD_GATEWAY, "分段上传没有正常结束".into()))
}

/// 分段上传的接收上限；设备名称/版本号远小于这个值。
const MAX_SEGMENTED_BYTES: usize = 256;

pub(crate) async fn exchange_frame(
    socket: &CanSocket,
    monitor: &Arc<Mutex<Monitor>>,
    node: NodeId,
    address: Address,
    payload: SdoPayload,
    stage: Stage,
) -> Result<SdoPayload, ApiError> {
    let node_raw = node.raw();
    let (reply, receiver) = oneshot::channel();
    {
        let mut monitor = monitor
            .lock()
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "诊断状态不可用".into()))?;
        if monitor.pending.contains_key(&node_raw) {
            return Err((StatusCode::CONFLICT, "该节点已有 SDO 请求".into()));
        }
        monitor.pending.insert(
            node_raw,
            Pending {
                address,
                reply: Some(reply),
                stage,
            },
        );
    }
    let _guard = PendingGuard {
        monitor: monitor.clone(),
        node: node_raw,
    };
    let frame = CanFrame::from_raw_id(u32::from(sdo::request_cob_id(node)), &payload)
        .expect("CANopen SDO 请求固定为标准帧");
    let frame = tokio::time::timeout(Duration::from_secs(1), async {
        socket.write_frame(frame).await.map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("发送 SDO 请求失败：{error}"),
            )
        })?;
        receiver
            .await
            .map_err(|_| (StatusCode::BAD_GATEWAY, "SDO 请求已取消".into()))
    })
    .await
    .map_err(|_| (StatusCode::GATEWAY_TIMEOUT, "等待 SDO 应答超时".into()))??;

    if let Ok((_, code)) = sdo::decode_abort(&frame) {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("设备返回 SDO abort 0x{code:08X}"),
        ));
    }
    Ok(frame)
}

pub(crate) fn observed_since(
    state: &AppState,
    node: u8,
    expected: NmtState,
    sent: Instant,
) -> bool {
    let Ok(monitor) = state.monitor.lock() else {
        return false;
    };
    if expected == NmtState::Initialising {
        return monitor.bootups.get(&node).is_some_and(|boot| *boot >= sent);
    }
    monitor
        .heartbeats
        .get(&node)
        .is_some_and(|beat| beat.received >= sent && beat.state == expected)
}

pub(crate) fn operational(state: &AppState, node: u8) -> bool {
    state.monitor.lock().is_ok_and(|monitor| {
        monitor.heartbeats.get(&node).is_some_and(|beat| {
            beat.state == NmtState::Operational
                && beat.received.elapsed() < Duration::from_millis(state.args.heartbeat_timeout_ms)
        })
    })
}

pub(crate) fn require_local(state: &AppState) -> Result<(), ApiError> {
    if state.args.listen.ip().is_loopback() {
        Ok(())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            "请通过本机监听地址发送 SDO 请求".into(),
        ))
    }
}

pub async fn read(
    State(state): State<AppState>,
    Json(request): Json<ReadRequest>,
) -> Result<Json<ReadResult>, ApiError> {
    require_local(&state)?;
    let control = state
        .control
        .try_lock()
        .map_err(|_| (StatusCode::CONFLICT, "有 CAN 操作正在执行".into()))?;
    let socket = control.socket()?;
    let node = validate_node(request.node)?;
    info!(
        node = node.raw(),
        index = request.index,
        subindex = request.subindex,
        "SDO 读取"
    );
    let data_type = request
        .data_type
        .map(|code| {
            DataType::from_index(code).ok_or((StatusCode::BAD_REQUEST, "未知数据类型".into()))
        })
        .transpose()?;
    let raw = exchange(
        &socket,
        &state.monitor,
        node,
        Address::new(request.index, request.subindex),
    )
    .await?;
    let value = data_type
        .map(|data_type| {
            Value::decode_le(data_type, &raw)
                .map(|value| display_value(&value))
                .map_err(|_| {
                    (
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "应答长度与所选类型不符".into(),
                    )
                })
        })
        .transpose()?;
    Ok(Json(ReadResult { raw, value }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteRequest {
    node: u8,
    index: u16,
    #[serde(default)]
    subindex: u8,
    data_type: Option<u16>,
    value: String,
    revision: u64,
    #[serde(default)]
    confirmed: bool,
}

pub async fn write(
    State(state): State<AppState>,
    Json(request): Json<WriteRequest>,
) -> Result<StatusCode, ApiError> {
    require_local(&state)?;
    if !request.confirmed {
        return Err((
            StatusCode::PRECONDITION_FAILED,
            "请先确认写入对象和数值".into(),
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
    let socket = control.socket()?;
    let node = validate_node(request.node)?;
    info!(
        node = node.raw(),
        index = request.index,
        subindex = request.subindex,
        "SDO 写入"
    );
    let address = Address::new(request.index, request.subindex);
    let data_type = request
        .data_type
        .map(|code| {
            DataType::from_index(code).ok_or((StatusCode::BAD_REQUEST, "未知数据类型".into()))
        })
        .transpose()?;
    let value = write_value(&request.value, data_type)?;
    write_expedited(&state, &socket, node, address, &value).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn write_expedited(
    state: &AppState,
    socket: &CanSocket,
    node: NodeId,
    address: Address,
    value: &Value,
) -> Result<(), ApiError> {
    let payload = sdo::encode_download_expedited(address, value).map_err(|_| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            "SDO 写入需使用 1–4 字节的值".into(),
        )
    })?;
    let response = exchange_frame(
        socket,
        &state.monitor,
        node,
        address,
        payload,
        Stage::Download,
    )
    .await?;
    sdo::decode_download_response(&response)
        .map_err(|_| (StatusCode::BAD_GATEWAY, "设备未确认 SDO 写入".into()))?;
    Ok(())
}

pub(crate) fn write_value(text: &str, data_type: Option<DataType>) -> Result<Value, ApiError> {
    let text = text.trim();
    let invalid = |message: &str| (StatusCode::UNPROCESSABLE_ENTITY, message.to_owned());
    let bad = || invalid("写入值与对象类型不符，或超过 4 字节");
    if let Some(kind) = data_type {
        if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
            let width = kind
                .fixed_size()
                .filter(|width| *width <= 4)
                .ok_or_else(bad)?;
            let raw = u32::from_str_radix(hex, 16).map_err(|_| bad())?;
            if (width < 4 && raw >= 1 << (width * 8)) || (kind == DataType::Boolean && raw > 1) {
                return Err(bad());
            }
            return Value::decode_le(kind, &raw.to_le_bytes()[..width]).map_err(|_| bad());
        }
        return Ok(match kind {
            DataType::Boolean => Value::Boolean(match text {
                "0" | "false" => false,
                "1" | "true" => true,
                _ => return Err(bad()),
            }),
            DataType::Integer8 => Value::Integer8(text.parse().map_err(|_| bad())?),
            DataType::Integer16 => Value::Integer16(text.parse().map_err(|_| bad())?),
            DataType::Integer32 => Value::Integer32(text.parse().map_err(|_| bad())?),
            DataType::Unsigned8 => Value::Unsigned8(text.parse().map_err(|_| bad())?),
            DataType::Unsigned16 => Value::Unsigned16(text.parse().map_err(|_| bad())?),
            DataType::Unsigned32 => Value::Unsigned32(text.parse().map_err(|_| bad())?),
            DataType::Real32 => Value::Real32(
                text.parse::<f32>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(bad)?,
            ),
            DataType::VisibleString if (1..=4).contains(&text.len()) => {
                Value::VisibleString(ByteString::from_str(text).map_err(|_| bad())?)
            }
            _ => return Err(bad()),
        });
    }
    let digits: String = text
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace())
        .collect();
    if digits.len() % 2 != 0
        || !(2..=8).contains(&digits.len())
        || !digits.bytes().all(|ch| ch.is_ascii_hexdigit())
    {
        return Err(invalid(
            "对象类型未知，请填写 1–4 字节的十六进制，例如 96 00",
        ));
    }
    let raw: Vec<_> = (0..digits.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&digits[index..index + 2], 16).expect("已校验十六进制"))
        .collect();
    Ok(Value::OctetString(
        ByteString::from_bytes(&raw).map_err(|_| bad())?,
    ))
}

pub(crate) fn display_value(value: &Value) -> String {
    match value {
        Value::VisibleString(bytes) => String::from_utf8_lossy(bytes.as_bytes()).into_owned(),
        _ => station_protocol::codec::value_to_f64(value)
            .map_or_else(|| format!("{value:?}"), |value| value.to_string()),
    }
}

pub(crate) fn validate_node(node: u8) -> Result<NodeId, ApiError> {
    if !(1..=127).contains(&node) {
        return Err((StatusCode::BAD_REQUEST, "节点 ID 必须在 1–127 之间".into()));
    }
    NodeId::new(node).map_err(|_| (StatusCode::BAD_REQUEST, "无效的节点 ID".into()))
}

#[derive(Deserialize)]
pub struct TpdoRequest {
    node: u8,
    pdo: u16,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Tpdo {
    pub(crate) raw_cob_id: u32,
    pub(crate) fields: Vec<TpdoField>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct TpdoField {
    pub(crate) index: u16,
    pub(crate) subindex: u8,
    pub(crate) offset: u16,
    pub(crate) bits: u8,
}

pub(crate) fn classic_pdo_id(raw_cob_id: u32) -> Option<u32> {
    let cob_id = raw_cob_id & 0x7ff;
    let reserved = matches!(cob_id, 0..=0x080 | 0x100..=0x180 | 0x581..=0x5ff | 0x601..=0x67f | 0x6e0..=0x6ff | 0x701..=0x7ff);
    (raw_cob_id & 0xbfff_f800 == 0 && !reserved).then_some(cob_id)
}

#[derive(Deserialize)]
pub struct NodeRequest {
    node: u8,
}

#[derive(Deserialize)]
pub struct NodeInfoRequest {
    node: u8,
    interface: Option<String>,
    generation: Option<u64>,
}

#[derive(Deserialize)]
pub struct NoteRequest {
    node: u8,
    #[serde(default)]
    note: String,
}

/// 空备注等于删除。备注是本地人工数据，只允许本机写。
pub async fn set_note(
    State(state): State<AppState>,
    Json(request): Json<NoteRequest>,
) -> Result<StatusCode, ApiError> {
    require_local(&state)?;
    let node = validate_node(request.node)?;
    state
        .notes
        .set(node.raw(), &request.note)
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("保存节点备注失败：{error}"),
            )
        })?;
    info!(node = node.raw(), "更新节点备注");
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeInfo {
    node: u8,
    generation: Option<u64>,
    /// 0x1008 设备名称；设备不支持分段上传时为空。
    name: Option<String>,
    /// 0x1000 设备类型（高 16 位设备类型，低 16 位规范号）。
    device_type: Option<u32>,
    /// 0x1018:01 厂商 ID。
    vendor_id: Option<u32>,
    /// 0x1018:02 产品代码。
    product_code: Option<u32>,
    /// 逐对象的失败原因，成功的对象照常返回。
    errors: Vec<String>,
    /// 设备库里匹配/绑定到的设备。
    #[serde(skip_serializing_if = "Option::is_none")]
    device_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_name: Option<String>,
}

async fn read_u32(
    socket: &CanSocket,
    monitor: &Arc<Mutex<Monitor>>,
    node: NodeId,
    address: Address,
) -> Result<u32, ApiError> {
    let bytes = exchange(socket, monitor, node, address).await?;
    let len = bytes.len();
    <[u8; 4]>::try_from(bytes)
        .map(u32::from_le_bytes)
        .map_err(|_| {
            (
                StatusCode::BAD_GATEWAY,
                format!("应答长度 {len} 不是 4 字节"),
            )
        })
}

/// 设备描述：0x1008 设备名称 + 0x1000 设备类型 + 0x1018 身份对象。
/// 任何一个对象读失败只记在 `errors` 里，不影响其它字段。
pub async fn node_info(
    State(state): State<AppState>,
    Json(request): Json<NodeInfoRequest>,
) -> Result<Json<NodeInfo>, ApiError> {
    require_local(&state)?;
    let control = state
        .control
        .try_lock()
        .map_err(|_| (StatusCode::CONFLICT, "有 CAN 操作正在执行".into()))?;
    let socket = control.socket()?;
    let node = validate_node(request.node)?;
    info!(node = node.raw(), "读取节点设备信息");
    let unavailable = || (StatusCode::INTERNAL_SERVER_ERROR, "诊断状态不可用".into());
    let generation = if request.interface.is_some() || request.generation.is_some() {
        Some(
            online_node(
                &state,
                node.raw(),
                request.interface.as_deref(),
                request.generation,
            )?
            .1
            .generation,
        )
    } else {
        state
            .monitor
            .lock()
            .map_err(|_| unavailable())?
            .generation(node.raw())
    };

    let mut errors = Vec::new();
    let name = match read_object(&socket, &state.monitor, node, Address::new(0x1008, 0)).await {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes)
                .trim_matches(|ch: char| ch == '\0' || ch.is_whitespace())
                .to_owned();
            (!text.is_empty()).then_some(text)
        }
        Err((_, message)) => {
            errors.push(format!("0x1008: {message}"));
            None
        }
    };
    // 0 表示设备没有实现该身份对象，按“没有”处理，不显示一串 0。
    let device_type = match read_u32(&socket, &state.monitor, node, Address::new(0x1000, 0)).await {
        Ok(value) => (value != 0).then_some(value),
        Err((_, message)) => {
            errors.push(format!("0x1000: {message}"));
            None
        }
    };
    let vendor_id = match read_u32(&socket, &state.monitor, node, Address::new(0x1018, 1)).await {
        Ok(value) => (value != 0).then_some(value),
        Err((_, message)) => {
            errors.push(format!("0x1018:01: {message}"));
            None
        }
    };
    let product_code = match read_u32(&socket, &state.monitor, node, Address::new(0x1018, 2)).await
    {
        Ok(value) => (value != 0).then_some(value),
        Err((_, message)) => {
            errors.push(format!("0x1018:02: {message}"));
            None
        }
    };

    if !state
        .monitor
        .lock()
        .map_err(|_| unavailable())?
        .record_identity(
            node.raw(),
            generation,
            Identity {
                vendor_id,
                product_code,
            },
        )
    {
        return Err((
            StatusCode::CONFLICT,
            "节点已重启或重新上线，请重新读取身份".into(),
        ));
    }

    // 已有绑定优先（身份可能读不到）；没有绑定时再按厂商/产品自动匹配。
    let interface = state
        .snapshot
        .lock()
        .ok()
        .and_then(|snapshot| snapshot.interface.clone());
    let (device_id, device_name) = match interface.as_deref() {
        None => (None, None),
        Some(interface) => match state.devices.bound_device(interface, node.raw()) {
            Some(device) => (Some(device.id), Some(device.name)),
            None => match (vendor_id, product_code) {
                (Some(vendor), Some(product)) => {
                    if let Some(device) = state.devices.match_identity(vendor, product) {
                        state.devices.bind_if_absent(interface, node.raw(), &device);
                        (Some(device.id), Some(device.name))
                    } else {
                        (None, None)
                    }
                }
                _ => (None, None),
            },
        },
    };

    Ok(Json(NodeInfo {
        node: node.raw(),
        generation,
        name,
        device_type,
        vendor_id,
        product_code,
        errors,
        device_id,
        device_name,
    }))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MappingResult {
    pdo: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    mapping: Option<MappingResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MappingSet {
    node: u8,
    direction: &'static str,
    results: Vec<MappingResult>,
}

pub async fn tpdo(
    State(state): State<AppState>,
    Json(request): Json<TpdoRequest>,
) -> Result<Json<MappingResponse>, ApiError> {
    read_mapping(&state, request, false).await
}

pub async fn rpdo(
    State(state): State<AppState>,
    Json(request): Json<TpdoRequest>,
) -> Result<Json<MappingResponse>, ApiError> {
    read_mapping(&state, request, true).await
}

pub async fn tpdo_all(
    State(state): State<AppState>,
    Json(request): Json<NodeRequest>,
) -> Result<Json<MappingSet>, ApiError> {
    read_all_mappings(&state, request, false).await
}

pub async fn rpdo_all(
    State(state): State<AppState>,
    Json(request): Json<NodeRequest>,
) -> Result<Json<MappingSet>, ApiError> {
    read_all_mappings(&state, request, true).await
}

/// 逐个读取 PDO1–4。设备没实现的通道只在该条上报错，不影响其它通道，
/// 这样“读取全部”在现场拿不到完整对象字典时也能用。
async fn read_all_mappings(
    state: &AppState,
    request: NodeRequest,
    receive: bool,
) -> Result<Json<MappingSet>, ApiError> {
    require_local(state)?;
    let control = state
        .control
        .try_lock()
        .map_err(|_| (StatusCode::CONFLICT, "有 CAN 操作正在执行".into()))?;
    let socket = control.socket()?;
    let node = validate_node(request.node)?;
    info!(node = node.raw(), rpdo = receive, "读取全部 PDO 映射");
    let mut results = Vec::new();
    for number in 1..=4 {
        match pdo_mapping(state, &socket, node, number, receive).await {
            Ok(mapping) => results.push(MappingResult {
                pdo: number,
                mapping: Some(pdo_monitor::describe_mapping(state, mapping, receive)?),
                error: None,
            }),
            Err((_, message)) => results.push(MappingResult {
                pdo: number,
                mapping: None,
                error: Some(message),
            }),
        }
    }
    Ok(Json(MappingSet {
        node: node.raw(),
        direction: if receive { "rpdo" } else { "tpdo" },
        results,
    }))
}

async fn read_mapping(
    state: &AppState,
    request: TpdoRequest,
    receive: bool,
) -> Result<Json<MappingResponse>, ApiError> {
    require_local(state)?;
    let control = state
        .control
        .try_lock()
        .map_err(|_| (StatusCode::CONFLICT, "有 CAN 操作正在执行".into()))?;
    let socket = control.socket()?;
    let node = validate_node(request.node)?;
    info!(
        node = node.raw(),
        pdo = request.pdo,
        rpdo = receive,
        "读取 PDO 映射"
    );
    let mapping = pdo_mapping(state, &socket, node, request.pdo, receive).await?;
    Ok(Json(pdo_monitor::describe_mapping(
        state, mapping, receive,
    )?))
}

pub(crate) async fn pdo_mapping(
    state: &AppState,
    socket: &CanSocket,
    node: NodeId,
    number: u16,
    receive: bool,
) -> Result<Tpdo, ApiError> {
    if !(1..=512).contains(&number) {
        return Err((StatusCode::BAD_REQUEST, "请选择 PDO1–512".into()));
    }
    let pdo = number - 1;
    let read = |address| exchange(socket, &state.monitor, node, address);
    let invalid = || (StatusCode::BAD_GATEWAY, "设备返回了无效的 PDO 参数".into());
    let communication = if receive { 0x1400 } else { 0x1800 };
    let raw_cob_id = u32::from_le_bytes(
        read(Address::new(communication + pdo, 1))
            .await?
            .try_into()
            .map_err(|_| invalid())?,
    );
    let map = (if receive { 0x1600 } else { 0x1a00 }) + pdo;
    let count: [u8; 1] = read(Address::new(map, 0))
        .await?
        .try_into()
        .map_err(|_| invalid())?;
    if count[0] > 64 {
        return Err(invalid());
    }
    let mut fields = Vec::new();
    let mut offset = 0u16;
    for subindex in 1..=count[0] {
        let entry: [u8; 4] = read(Address::new(map, subindex))
            .await?
            .try_into()
            .map_err(|_| invalid())?;
        let bits = entry[0];
        if bits == 0 || offset + u16::from(bits) > 64 {
            return Err(invalid());
        }
        fields.push(TpdoField {
            index: u16::from_le_bytes([entry[2], entry[3]]),
            subindex: entry[1],
            offset,
            bits,
        });
        offset += u16::from(bits);
    }
    Ok(Tpdo { raw_cob_id, fields })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observes_only_default_sync_frames_with_a_valid_length() {
        let mut monitor = Monitor::default();
        let timeout = Duration::from_secs(1);
        let mut observed = monitor.external_sync.subscribe();
        monitor.receive(0x080, &[1, 2], timeout);
        assert!(!observed.has_changed().unwrap());
        monitor.receive(0x080, &[], timeout);
        assert!(observed.borrow_and_update().is_some());
        monitor.receive(0x080, &[1], timeout);
        assert!(observed.has_changed().unwrap());
    }

    #[test]
    fn heartbeat_generation_invalidates_old_identity_on_boot_or_reappearance() {
        let mut monitor = Monitor::default();
        let timeout = Duration::from_secs(1);
        let identity = Identity {
            vendor_id: Some(1),
            product_code: Some(2),
        };
        monitor.receive(0x710, &[5], timeout);
        let first = monitor.generation(16);
        assert!(monitor.record_identity(16, first, identity));

        monitor.receive(0x710, &[5], timeout);
        assert_eq!(monitor.generation(16), first);
        assert!(monitor.presence(16, timeout).unwrap().identity.is_some());

        monitor.receive(0x710, &[0], timeout);
        monitor.receive(0x710, &[5], timeout);
        let after_boot = monitor.generation(16);
        assert_ne!(after_boot, first);
        assert!(!monitor.record_identity(16, first, identity));
        assert!(monitor.presence(16, timeout).unwrap().identity.is_none());
        assert!(monitor.record_identity(16, after_boot, identity));

        monitor.heartbeats.get_mut(&16).unwrap().received = Instant::now() - timeout;
        monitor.receive(0x710, &[5], timeout);
        assert_ne!(monitor.generation(16), after_boot);
        assert!(monitor.presence(16, timeout).unwrap().identity.is_none());
    }
}
