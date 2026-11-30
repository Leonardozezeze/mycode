use std::sync::Arc;

use axum::{extract::State, http::StatusCode, Json};
use canopen_rs::{
    datatypes::{DataType, Value},
    NodeId,
};
use serde::{Deserialize, Serialize};
use socketcan::tokio::CanSocket;
use station_protocol::codec::pack_fields;

use crate::{
    commands::{check_revision, invalid, send, ApiError, Outcome},
    diagnostics::{self, Tpdo},
    AppState,
};

#[derive(Deserialize)]
pub struct FieldValue {
    text: String,
    #[serde(rename = "dataType")]
    data_type: Option<u16>,
}

#[derive(Deserialize)]
pub struct FrameRequest {
    node: u8,
    pdo: u16,
    revision: u64,
    mapping: Tpdo,
    values: Vec<FieldValue>,
}

#[derive(Deserialize)]
pub struct SendRequest {
    #[serde(flatten)]
    frame: FrameRequest,
    preview: Frame,
    #[serde(default)]
    confirmed: bool,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    cob_id: u32,
    payload: Vec<u8>,
}

pub async fn preview(
    State(state): State<AppState>,
    Json(request): Json<FrameRequest>,
) -> Result<Json<Frame>, ApiError> {
    diagnostics::require_local(&state)?;
    check_revision(&state, request.revision)?;
    diagnostics::validate_node(request.node)?;
    Ok(Json(request.frame()?))
}

pub async fn send_manual(
    State(state): State<AppState>,
    Json(request): Json<SendRequest>,
) -> Result<Json<Outcome>, ApiError> {
    diagnostics::require_local(&state)?;
    if !request.confirmed {
        return Err((
            StatusCode::PRECONDITION_FAILED,
            "请确认 RPDO 目标和预览数据".into(),
        ));
    }
    let control = state
        .control
        .try_lock()
        .map_err(|_| (StatusCode::CONFLICT, "有 CAN 操作正在执行".into()))?;
    let request_frame = request.frame;
    check_revision(&state, request_frame.revision)?;
    let node = diagnostics::validate_node(request_frame.node)?;
    let frame = request_frame.frame()?;
    if frame != request.preview {
        return Err((
            StatusCode::CONFLICT,
            "发送数据与预览不一致，请重新预览".into(),
        ));
    }
    let socket = control.socket()?;
    let mapping = read_live_mapping(&state, &socket, node, request_frame.pdo).await?;
    if mapping != request_frame.mapping {
        return Err((
            StatusCode::CONFLICT,
            "设备端 RPDO 映射或 COB-ID 已变化，请重新读取映射".into(),
        ));
    }
    send_frame(&state, &socket, node, request_frame.pdo, frame).await
}

pub(crate) async fn send_shortcut(
    state: &AppState,
    socket: &Arc<CanSocket>,
    node: NodeId,
    number: u32,
    values: &[String],
) -> Result<Json<Outcome>, ApiError> {
    let number = u16::try_from(number)
        .ok()
        .filter(|number| *number < 4)
        .ok_or_else(|| invalid("请选择 RPDO1–4"))?
        + 1;
    let mapping = read_live_mapping(state, socket, node, number).await?;
    let raw = values
        .iter()
        .map(|text| raw_value(text, None, 0))
        .collect::<Result<Vec<_>, _>>()?;
    send_frame(state, socket, node, number, pack(&mapping, &raw)?).await
}

async fn read_live_mapping(
    state: &AppState,
    socket: &CanSocket,
    node: NodeId,
    number: u16,
) -> Result<Tpdo, ApiError> {
    require_operational(state, node)?;
    diagnostics::pdo_mapping(state, socket, node, number, true).await
}

fn require_operational(state: &AppState, node: NodeId) -> Result<(), ApiError> {
    if !diagnostics::operational(state, node.raw()) {
        return Err(invalid("RPDO 需要节点处于运行状态，并且心跳有效"));
    }
    Ok(())
}

async fn send_frame(
    state: &AppState,
    socket: &Arc<CanSocket>,
    node: NodeId,
    number: u16,
    frame: Frame,
) -> Result<Json<Outcome>, ApiError> {
    require_operational(state, node)?;
    send(socket, frame.cob_id, &frame.payload).await?;
    tracing::info!(
        node = node.raw(),
        pdo = number,
        cob_id = frame.cob_id,
        "RPDO 已发送"
    );
    Ok(Json(Outcome {
        message: format!(
            "节点 0x{:02X} · RPDO{number} 已发送 · COB-ID 0x{:03X}",
            node.raw(),
            frame.cob_id
        ),
        raw: Some(frame.payload),
    }))
}

impl FrameRequest {
    fn frame(&self) -> Result<Frame, ApiError> {
        if !(1..=512).contains(&self.pdo) {
            return Err(invalid("请选择 RPDO1–512"));
        }
        if self.values.len() != self.mapping.fields.len() || self.values.len() > 64 {
            return Err(invalid("发送值数量与 RPDO 映射不符"));
        }
        let raw = self
            .values
            .iter()
            .zip(&self.mapping.fields)
            .map(|(value, field)| {
                raw_value(&value.text, value.data_type, field.bits).map_err(|(_, message)| {
                    (
                        StatusCode::UNPROCESSABLE_ENTITY,
                        format!("0x{:04X}:{:02X} · {message}", field.index, field.subindex),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        pack(&self.mapping, &raw)
    }
}

fn raw_value(text: &str, data_type: Option<u16>, bits: u8) -> Result<u64, ApiError> {
    let text = text.trim();
    let bad = || invalid("请输入与字段类型匹配的数值，或使用 0x 开头的原始位值");
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).map_err(|_| bad());
    }
    let Some(code) = data_type else {
        return text.parse().map_err(|_| bad());
    };
    let kind = DataType::from_index(code)
        .filter(|kind| {
            (*kind == DataType::Boolean && bits == 1)
                || kind.fixed_size() == Some(usize::from(bits) / 8) && bits % 8 == 0
        })
        .ok_or_else(bad)?;
    let value = match kind {
        DataType::Integer64 => Value::Integer64(text.parse().map_err(|_| bad())?),
        DataType::Unsigned64 => Value::Unsigned64(text.parse().map_err(|_| bad())?),
        DataType::Real64 => Value::Real64(
            text.parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .ok_or_else(bad)?,
        ),
        _ => diagnostics::write_value(text, Some(kind)).map_err(|_| bad())?,
    };
    let mut bytes = [0; 8];
    value.encode_le(&mut bytes).map_err(|_| bad())?;
    Ok(u64::from_le_bytes(bytes))
}

fn pack(mapping: &Tpdo, values: &[u64]) -> Result<Frame, ApiError> {
    let Some(cob_id) =
        diagnostics::classic_pdo_id(mapping.raw_cob_id).filter(|_| !mapping.fields.is_empty())
    else {
        return Err(invalid("RPDO 映射为空、被禁用或 COB-ID 不能用于标准 PDO"));
    };
    let mut bits = 0u32;
    let mut fields = Vec::with_capacity(mapping.fields.len());
    for field in &mapping.fields {
        if u32::from(field.offset) != bits || field.bits == 0 {
            return Err(invalid("RPDO 字段偏移或位宽无效"));
        }
        fields.push((bits, u32::from(field.bits)));
        bits += u32::from(field.bits);
    }
    let payload = pack_fields(&fields, values, bits.div_ceil(8) as usize)
        .ok_or_else(|| invalid("字段数量或数值超出 RPDO 映射位宽"))?;
    Ok(Frame { cob_id, payload })
}
