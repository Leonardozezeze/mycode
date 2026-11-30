use std::time::{Duration, Instant};

use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use station_protocol::codec::{extract_field, value_to_f64, DataType, Value, MAX_CLASSIC_PAYLOAD};

use crate::{
    commands::ApiError,
    diagnostics::{classic_pdo_id, Tpdo},
    AppState,
};

const STANDARD_ID_COUNT: usize = 0x800;

#[derive(Clone, Copy)]
struct LastFrame {
    payload: [u8; MAX_CLASSIC_PAYLOAD],
    len: usize,
    count: u64,
    received: Instant,
    time_ms: u64,
}

pub struct FrameCache(Box<[Option<LastFrame>]>);

impl Default for FrameCache {
    fn default() -> Self {
        Self(vec![None; STANDARD_ID_COUNT].into_boxed_slice())
    }
}

impl FrameCache {
    pub fn clear(&mut self) {
        self.0.fill(None);
    }

    pub fn capture(&mut self, id: u32, bytes: &[u8], (received, time_ms): (Instant, u64)) {
        let Some(slot) = self.0.get_mut(id as usize) else {
            return;
        };
        let mut payload = [0; MAX_CLASSIC_PAYLOAD];
        let Some(valid) = payload.get_mut(..bytes.len()) else {
            return;
        };
        valid.copy_from_slice(bytes);
        let count = slot.map_or(1, |frame| frame.count.saturating_add(1));
        *slot = Some(LastFrame {
            payload,
            len: bytes.len(),
            count,
            received,
            time_ms,
        });
    }

    fn latest(&self, id: u32) -> Option<LastFrame> {
        self.0.get(id as usize).copied().flatten()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WatchBaseline {
    cob_id: u32,
    after_frames: u64,
}

#[derive(Serialize)]
pub struct MappingResponse {
    #[serde(flatten)]
    mapping: Tpdo,
    #[serde(skip_serializing_if = "Option::is_none")]
    watch: Option<WatchBaseline>,
}

pub fn describe_mapping(
    state: &AppState,
    mapping: Tpdo,
    is_rpdo: bool,
) -> Result<MappingResponse, ApiError> {
    let mut watch = None;
    if let Some(cob_id) = classic_pdo_id(mapping.raw_cob_id).filter(|_| !is_rpdo) {
        let snapshot = state.snapshot.lock().map_err(|_| unavailable())?;
        let after_frames = snapshot
            .pdo_frames
            .latest(cob_id)
            .map_or(0, |frame| frame.count);
        // 读取映射完成前收到的帧可能属于旧映射，等下一帧再解析。
        watch = Some(WatchBaseline {
            cob_id,
            after_frames,
        });
    }
    Ok(MappingResponse { mapping, watch })
}

#[derive(Deserialize)]
pub struct LiveRequest {
    revision: u64,
    mappings: Vec<WatchMapping>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WatchMapping {
    cob_id: u32,
    after_frames: u64,
    fields: Vec<Field>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Field {
    offset: u32,
    bits: u32,
    data_type: Option<u16>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    frames: u64,
    time_ms: u64,
    stale: bool,
    payload: Vec<u8>,
    matches_length: bool,
    fields: Vec<FieldValue>,
}

#[derive(Serialize)]
struct FieldValue {
    raw: String,
    value: Option<String>,
}

fn unavailable() -> ApiError {
    (StatusCode::INTERNAL_SERVER_ERROR, "采集状态不可用".into())
}

pub async fn live(
    State(state): State<AppState>,
    Json(request): Json<LiveRequest>,
) -> Result<Json<Vec<Option<Observation>>>, ApiError> {
    let invalid = || (StatusCode::BAD_REQUEST, "无效的 TPDO 监视映射".into());
    if !(1..=4).contains(&request.mappings.len()) {
        return Err(invalid());
    }
    let lengths = request
        .mappings
        .iter()
        .map(|mapping| {
            if mapping.cob_id > 0x7ff
                || classic_pdo_id(mapping.cob_id).is_none()
                || mapping.fields.len() > 64
            {
                return Err(invalid());
            }
            let mut bits = 0;
            for field in &mapping.fields {
                if field.offset != bits || field.bits == 0 || field.bits > 64 - bits {
                    return Err(invalid());
                }
                bits += field.bits;
            }
            Ok(bits.div_ceil(8) as usize)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let frames = {
        let snapshot = state.snapshot.lock().map_err(|_| unavailable())?;
        if snapshot.revision != request.revision {
            return Err((
                StatusCode::CONFLICT,
                "CAN 接口或工程已切换，请重新读取映射".into(),
            ));
        }
        request
            .mappings
            .iter()
            .map(|mapping| {
                snapshot
                    .pdo_frames
                    .latest(mapping.cob_id)
                    .filter(|frame| frame.count > mapping.after_frames)
            })
            .collect::<Vec<_>>()
    };
    let stale = Duration::from_millis(state.args.stale_ms);
    Ok(Json(
        frames
            .into_iter()
            .zip(request.mappings)
            .zip(lengths)
            .map(|((frame, mapping), length)| {
                frame.map(|frame| describe_frame(frame, mapping, length, stale))
            })
            .collect(),
    ))
}

fn describe_frame(
    frame: LastFrame,
    mapping: WatchMapping,
    expected_len: usize,
    stale_after: Duration,
) -> Observation {
    let payload = &frame.payload[..frame.len];
    let matches_length = frame.len == expected_len;
    let fields = if matches_length {
        mapping
            .fields
            .into_iter()
            .filter_map(|field| {
                let raw = extract_field(payload, field.offset, field.bits)?;
                Some(FieldValue {
                    raw: format!("0x{raw:0width$X}", width = field.bits.div_ceil(4) as usize),
                    value: field
                        .data_type
                        .and_then(|code| decode(code, field.bits, raw)),
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    Observation {
        frames: frame.count - mapping.after_frames,
        time_ms: frame.time_ms,
        stale: frame.received.elapsed() >= stale_after,
        payload: payload.to_vec(),
        matches_length,
        fields,
    }
}

fn decode(code: u16, bits: u32, raw: u64) -> Option<String> {
    let kind = DataType::from_index(code)?;
    let bytes = kind.fixed_size()?;
    if (kind != DataType::Boolean || bits != 1) && bytes * 8 != bits as usize {
        return None;
    }
    match Value::decode_le(kind, &raw.to_le_bytes()[..bytes]).ok()? {
        Value::Integer64(value) => Some(value.to_string()),
        Value::Unsigned64(value) => Some(value.to_string()),
        Value::Real32(value) => value.is_finite().then(|| value.to_string()),
        Value::Real64(value) => value.is_finite().then(|| value.to_string()),
        value => value_to_f64(&value).map(|value| value.to_string()),
    }
}
