//! WebSocket 消息契约。
//!
//! 这些结构原先写在 `station-core/src/main.rs` 里，只给本机服务用。
//! 挪到协议层是因为它们同样是**上下位机/前后端共享的契约**：
//! 前端类型由 ts-rs 从这里生成，字段改名时两边一起变，不会漂移。
//!
//! 序列化形状保持原样：`t` 是判别字段，取值 `hello` / `batch` / `stats`；
//! 其余字段 camelCase。`t` 用 `&'static str` 承载，TS 侧通过 `#[ts(type)]`
//! 固定成各自的消息字面量，这样前端 `msg.t === 'hello'` 才能正确收窄联合类型。

use serde::Serialize;
use ts_rs::TS;

use crate::config::ProjectConfig;

/// 一路信号的元信息，前端靠它建图例和坐标轴。
#[derive(Serialize, TS, Clone, Debug)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct SignalMeta {
    pub id: String,
    pub name: String,
    pub unit: String,
}

/// 一次推送的采样批次。
///
/// `values` 与 `hello` 里的 signals 顺序一一对应；尚未收到数据的通道为 `null`，
/// 前端画成断线，**不是 0**——把「没数据」画成 0 是这类软件最常见的误导。
#[derive(Serialize, TS, Clone, Debug)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct Batch {
    #[serde(rename = "t")]
    #[ts(type = "\"batch\"")]
    pub kind: &'static str,
    // JSON 里是数字；ts-rs 默认把 u64 映射成 bigint，前端对不上。
    #[ts(type = "number")]
    pub time_ms: u64,
    pub values: Vec<Option<f64>>,
    #[ts(type = "Array<number | null>")]
    pub last_valid_ms: Vec<Option<u64>>,
    /// 每路依次是：均值、最小值、最大值、峰峰值。
    /// 用 `Vec<Vec<_>>` 而不是 `[Option<f64>; 4]`，JSON 形状不变，
    /// 但生成的 TS 类型更直白（`Array<Array<number | null>>`）。
    pub aggregates: Vec<Vec<Option<f64>>>,
    #[ts(type = "number")]
    pub revision: u64,
}

/// 周期统计，让前端能判断总线是否还在动。
#[derive(Serialize, TS, Clone, Debug)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    #[serde(rename = "t")]
    #[ts(type = "\"stats\"")]
    pub kind: &'static str,
    #[ts(type = "number")]
    pub revision: u64,
    #[ts(type = "number")]
    pub frames: u64,
    pub hz: f64,
    pub recording: RecordingStatus,
}

#[derive(Serialize, TS, Clone, Debug)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum RecordingStatus {
    Disabled,
    WaitingForCan,
    WaitingForSignals,
    WaitingForData,
    Recording,
    Failed { message: String },
}

/// WebSocket 建连后的第一条消息：接口、工程与通道顺序都在这里。
#[derive(Serialize, TS, Clone, Debug)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    #[serde(rename = "t")]
    #[ts(type = "\"hello\"")]
    pub kind: &'static str,
    pub interface: Option<String>,
    pub cob_id: Option<String>,
    pub push_hz: f64,
    /// 服务启动时刻的 Unix 毫秒，前端用它把 x 轴换算成相对秒。
    #[ts(type = "number")]
    pub t0_ms: u64,
    pub signals: Vec<SignalMeta>,
    #[ts(type = "number")]
    pub revision: u64,
    pub project: Option<ProjectConfig>,
}
