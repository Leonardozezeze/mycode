//! 运行日志：把 `tracing` 事件收进环形缓冲，供网页日志面板增量读取。
//!
//! 为什么放在后端而不是前端：
//! - CAN、归档、SDO/UART 的错误本来就发生在服务进程里，前端看不到；
//! - 浏览器刷新、换机器、远程访问都应该看到同一份日志；
//! - 日志由服务统一落盘/缓冲，不受某个页面生命周期影响。
//!
//! 这里只做内存缓冲（最近 [`CAPACITY`] 条）；需要长期审计时再接文件。

use std::{
    collections::VecDeque,
    fmt::Write as _,
    sync::{Arc, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    extract::{Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use tracing::{
    field::{Field, Visit},
    Event, Subscriber,
};
use tracing_subscriber::{layer::Context, Layer};

use crate::AppState;

const CAPACITY: usize = 2000;
const DEFAULT_LIMIT: usize = 500;

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// 单调递增的序号，前端用它做增量拉取。
    pub seq: u64,
    pub time_ms: u64,
    pub level: &'static str,
    /// `tracing` 的 target，通常是模块路径，例如 `station_core::can_link`。
    pub target: String,
    pub message: String,
}

#[derive(Default)]
pub struct LogBus {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    entries: VecDeque<Entry>,
    next: u64,
}

fn lock(inner: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    // 日志线程绝不能因为某个锁中毒而 panic。
    inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

impl LogBus {
    pub fn push(&self, level: &'static str, target: &str, message: String) {
        let mut inner = lock(&self.inner);
        let seq = inner.next;
        inner.next += 1;
        if inner.entries.len() == CAPACITY {
            inner.entries.pop_front();
        }
        inner.entries.push_back(Entry {
            seq,
            time_ms: now_ms(),
            level,
            target: target.to_owned(),
            message,
        });
    }

    /// `after` 为 `None` 时返回缓冲区末尾；否则返回序号 >= after 的条目。
    /// 返回值第二个元素是下一次请求应该带的 `after`。
    fn since(&self, after: Option<u64>, limit: usize) -> (Vec<Entry>, u64) {
        let inner = lock(&self.inner);
        let end = inner.next;
        let start = match after {
            Some(after) => after.min(end),
            None => end.saturating_sub(limit as u64),
        };
        let entries: Vec<Entry> = inner
            .entries
            .iter()
            .filter(|entry| entry.seq >= start)
            .take(limit)
            .cloned()
            .collect();
        let next = entries.last().map_or(end, |entry| entry.seq + 1);
        (entries, next)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Response {
    entries: Vec<Entry>,
    next: u64,
}

#[derive(Deserialize)]
pub struct Params {
    after: Option<u64>,
    limit: Option<usize>,
}

pub async fn list(State(state): State<AppState>, Query(params): Query<Params>) -> Json<Response> {
    let limit = params.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, CAPACITY);
    let (entries, next) = state.logs.since(params.after, limit);
    Json(Response { entries, next })
}

/// 把 tracing 事件转成日志条目。字段里的 `message` 是正文，
/// 其余键值（如 `error=...`、`interface=can0`）依次附在后面。
#[derive(Default)]
struct MessageVisitor {
    message: String,
    fields: Vec<(String, String)>,
}

impl MessageVisitor {
    fn finish(self) -> String {
        let mut out = self.message;
        for (key, value) in self.fields {
            if !out.is_empty() {
                out.push(' ');
            }
            let _ = write!(out, "{key}={value}");
        }
        out
    }
}

impl Visit for MessageVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_owned();
        } else {
            self.fields
                .push((field.name().to_owned(), value.to_owned()));
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let text = format!("{value:?}");
        if field.name() == "message" {
            self.message = text;
        } else {
            self.fields.push((field.name().to_owned(), text));
        }
    }
}

pub struct LogLayer {
    bus: Arc<LogBus>,
}

impl<S: Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>> Layer<S> for LogLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        let metadata = event.metadata();
        self.bus.push(
            metadata.level().as_str(),
            metadata.target(),
            visitor.finish(),
        );
    }
}

pub fn log_layer(bus: Arc<LogBus>) -> LogLayer {
    LogLayer { bus }
}
