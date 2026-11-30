//! station-core：CANopen 采集服务。
//!
mod can_link;
mod commands;
mod decode;
mod devices;
mod diagnostics;
mod eds;
mod history;
mod logbus;
mod notes;
mod pdo_monitor;
mod project;
mod recording;
mod rpdo;
mod serial_link;
mod templates;
#[cfg(test)]
mod tests;

use project::Channel;
use station_protocol::{
    wire::{Batch, Hello, RecordingStatus, SignalMeta, Stats},
    ProjectConfig,
};
use std::path::{Path, PathBuf};

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex, TryLockError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        DefaultBodyLimit, Path as RoutePath, State,
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use clap::Parser;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
// raw_id() 来自 Frame，data() 来自 EmbeddedFrame，两个 trait 都要在作用域里。
use socketcan::{tokio::CanSocket, CanFrame, EmbeddedFrame, Frame};
use tokio::sync::broadcast;
use tracing::{error, info, warn};

/// 采集服务命令行参数。
#[derive(Parser, Debug)]
#[command(name = "station-core", version, about = "CANopen 采集服务")]
struct Args {
    /// 模板目录。默认使用项目根目录下的 templates。
    #[arg(long)]
    templates: Option<PathBuf>,

    /// 录制目录。默认使用项目根目录下的 recordings。
    #[arg(long)]
    record_dir: Option<PathBuf>,

    /// 关闭本次运行的自动录制，仍可以查看历史会话。
    #[arg(long)]
    no_record: bool,

    /// 网页历史会话目录。默认与录制目录相同。
    #[arg(long)]
    history_dir: Option<PathBuf>,

    /// 节点备注文件。默认使用项目根目录下的 node-notes.json。
    #[arg(long)]
    notes_file: Option<PathBuf>,

    /// 设备库 JSON。默认使用项目根目录下的 devices.json。
    #[arg(long)]
    devices: Option<PathBuf>,

    /// EDS 文件目录。默认使用项目根目录下的 eds。
    #[arg(long)]
    eds_dir: Option<PathBuf>,

    /// 信号过期时间（毫秒）
    #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u64).range(1..))]
    stale_ms: u64,

    /// 节点心跳超时（毫秒）。
    #[arg(long, default_value_t = 3000, value_parser = clap::value_parser!(u64).range(1..))]
    heartbeat_timeout_ms: u64,

    /// 启动时连接的 SocketCAN 接口。省略时在网页中手动连接。
    #[arg(short, long)]
    interface: Option<String>,

    /// 跳过启动连接，优先于 --interface。
    #[arg(long)]
    no_can: bool,

    /// 要监听的 COB-ID（十六进制）。仅用于演示模式，默认 0x180。
    #[arg(long, default_value = "0x180", value_parser = parse_hex)]
    cob_id: u32,

    /// HTTP/WebSocket 监听地址
    #[arg(short, long, default_value = "127.0.0.1:8787")]
    listen: SocketAddr,

    /// 推送频率（Hz）。采集可能上千帧/秒，但绝不逐帧推给浏览器，
    /// 而是按这个频率推「最新快照」——画图不需要更高的刷新率。
    #[arg(long, default_value_t = 30.0, value_parser = parse_push_hz)]
    push_hz: f64,

    /// 控制台串口（如 /dev/ttyUSB0）。省略时可在网页「通信配置」连接。
    #[arg(long)]
    serial: Option<PathBuf>,

    /// 控制台串口波特率，8N1。
    #[arg(long, default_value_t = 115_200, value_parser = clap::value_parser!(u32).range(1..))]
    baud: u32,
}

struct DataPaths {
    templates: PathBuf,
    notes_file: PathBuf,
    devices: PathBuf,
    eds_dir: PathBuf,
    record_dir: Option<PathBuf>,
    history_dir: PathBuf,
}

impl Args {
    fn startup_interface(&self) -> Option<&str> {
        if self.no_can {
            return None;
        }
        self.interface.as_deref()
    }

    fn data_paths(&self, working_dir: &Path) -> DataPaths {
        let data_dir = working_dir
            .ancestors()
            .find(|directory| {
                directory.join("crates/core/Cargo.toml").is_file()
                    && directory.join("crates/protocol/Cargo.toml").is_file()
                    && directory.join("web/vite.config.ts").is_file()
            })
            .unwrap_or(working_dir);
        let resolve = |configured: Option<&Path>, default: &str| {
            configured.map_or_else(|| data_dir.join(default), |path| working_dir.join(path))
        };
        let recordings = resolve(self.record_dir.as_deref(), "recordings");
        DataPaths {
            templates: resolve(self.templates.as_deref(), "templates"),
            notes_file: resolve(self.notes_file.as_deref(), "node-notes.json"),
            devices: resolve(self.devices.as_deref(), "devices.json"),
            eds_dir: resolve(self.eds_dir.as_deref(), "eds"),
            record_dir: (!self.no_record).then(|| recordings.clone()),
            history_dir: self
                .history_dir
                .as_ref()
                .map_or(recordings, |path| working_dir.join(path)),
        }
    }
}

fn parse_push_hz(text: &str) -> Result<f64, String> {
    let value: f64 = text.trim().parse().map_err(|e| format!("{text}: {e}"))?;
    if (1.0..=240.0).contains(&value) {
        Ok(value)
    } else {
        Err(format!("{text}: 推送频率需在 1～240 Hz 之间"))
    }
}

/// 不带 0x 前缀时也按十六进制理解，和上位机工程配置的习惯一致。
fn parse_hex(text: &str) -> Result<u32, String> {
    let trimmed = text.trim();
    let digits = match trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        Some(rest) => rest,
        None => trimmed,
    };
    let id = u32::from_str_radix(digits, 16).map_err(|e| format!("{trimmed}: {e}"))?;
    if id > 0x7ff {
        return Err("COB-ID 超过标准帧范围".into());
    }
    Ok(id)
}

// WS 消息结构定义在 station-protocol::wire：前后端共用同一份契约，
// 前端类型由 ts-rs 生成，避免两套定义漂移。

/// 映射、元信息与采样槽位在同一把锁下切换。
struct Snapshot {
    revision: u64,
    interface: Option<String>,
    frames: u64,
    bus_frames: u64,
    pdo_frames: pdo_monitor::FrameCache,
    last_bus_frame_ms: u64,
    project: Option<Arc<ProjectConfig>>,
    plan: Option<project::Plan>,
    signals: Vec<SignalMeta>,
    layout: Option<Arc<recording::Layout>>,
    channels: Vec<Channel>,
    last_frame_ms: u64,
}

impl Snapshot {
    fn new(project: Option<ProjectConfig>, stale_ms: u64) -> Result<Self, String> {
        let (signals, plan) = if let Some(config) = &project {
            let plan = project::compile(config).map_err(|error| error.to_string())?;
            let signals = config
                .signals
                .iter()
                .map(|signal| SignalMeta {
                    id: signal.id.clone(),
                    name: signal.name.clone(),
                    unit: signal.unit.clone(),
                })
                .collect();
            (signals, Some(plan))
        } else {
            let signals = (0..decode::LANE_COUNT)
                .map(|i| SignalMeta {
                    id: format!("tpdo.lane{i}"),
                    name: format!("TPDO f32 通道 {i}"),
                    unit: String::new(),
                })
                .collect();
            (signals, None)
        };
        let signals: Vec<SignalMeta> = signals;
        let layout = project
            .as_ref()
            .and_then(|config| recording::Layout::for_project(config, stale_ms))
            .map(Arc::new);
        Ok(Self {
            revision: 0,
            interface: None,
            frames: 0,
            bus_frames: 0,
            pdo_frames: Default::default(),
            last_bus_frame_ms: 0,
            layout,
            project: project.map(Arc::new),
            plan,
            channels: vec![Channel::default(); signals.len()],
            signals,
            last_frame_ms: 0,
        })
    }

    fn hello(&self, state: &AppState) -> Hello {
        Hello {
            kind: "hello",
            interface: self.interface.clone(),
            cob_id: self
                .project
                .is_none()
                .then(|| format!("{:#05X}", state.args.cob_id)),
            push_hz: state.args.push_hz,
            t0_ms: state.t0_ms,
            signals: self.signals.clone(),
            project: self.project.as_deref().cloned(),
            revision: self.revision,
        }
    }
}

#[derive(Clone)]
struct AppState {
    args: Arc<Args>,
    record_dir: Option<PathBuf>,
    history_dir: PathBuf,
    monitor: Arc<Mutex<diagnostics::Monitor>>,
    control: Arc<tokio::sync::Mutex<commands::Control>>,
    serial: Arc<serial_link::SerialLink>,
    logs: Arc<logbus::LogBus>,
    /// 正在写入的归档会话文件，历史清理要跳过它。
    recording: Arc<Mutex<recording::RecorderState>>,
    notes: Arc<notes::NoteStore>,
    devices: Arc<devices::DeviceStore>,
    templates: Arc<templates::Templates>,
    /// 当前运行中的模板文件名；用 PUT /api/project 自定义应用时为 None。
    active_template: Arc<Mutex<Option<String>>>,
    t0_ms: u64,
    started: Instant,
    snapshot: Arc<Mutex<Snapshot>>,
    tx: broadcast::Sender<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    // 日志同时写 stdout 和内存环形缓冲，网页日志面板从后者增量读取。
    let logs = Arc::new(logbus::LogBus::default());
    {
        use tracing_subscriber::prelude::*;
        tracing_subscriber::registry()
            .with(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
            )
            .with(tracing_subscriber::fmt::layer())
            .with(logbus::log_layer(logs.clone()))
            .init();
    }

    let args = Args::parse();
    let startup_interface = args.startup_interface().map(str::to_owned);
    info!(
        interface = startup_interface.as_deref().unwrap_or("等待网页连接"),
        cob_id = format!("{:#05X}", args.cob_id),
        listen = %args.listen,
        push_hz = args.push_hz,
        "启动 station-core"
    );

    let paths = args.data_paths(&std::env::current_dir()?);
    info!(
        templates = %paths.templates.display(),
        devices = %paths.devices.display(),
        eds = %paths.eds_dir.display(),
        notes = %paths.notes_file.display(),
        "使用本地配置路径"
    );
    if let Some(directory) = &paths.record_dir {
        info!(directory = %directory.display(), "自动录制已启用");
    }
    let templates = Arc::new(templates::Templates::new(paths.templates));
    if let Err(error) = templates.ensure() {
        warn!(%error, "创建模板目录失败");
    }
    let (snapshot, active_template) = startup_snapshot(&templates, args.stale_ms)?;
    if paths.record_dir.is_some() && snapshot.project.is_none() {
        warn!("尚未加载模板，录制会在应用模板后开始");
    }
    let notes = Arc::new(notes::NoteStore::load(paths.notes_file));
    let devices = Arc::new(devices::DeviceStore::load(paths.devices, paths.eds_dir));

    // 立刻丢掉这个 receiver：`let (tx, _rx)` 里的 `_rx` 是具名绑定，
    // 会活到 main 结束，导致 receiver_count() 永远 >= 1——
    // 既让 healthz 的 clients 虚高，也让推送任务在没有客户端时白做序列化。
    let (tx, rx) = broadcast::channel::<String>(256);
    drop(rx);
    let state = AppState {
        t0_ms: now_ms(),
        started: Instant::now(),
        snapshot: Arc::new(Mutex::new(snapshot)),
        args: Arc::new(args),
        record_dir: paths.record_dir,
        history_dir: paths.history_dir,
        monitor: Arc::default(),
        control: Arc::default(),
        serial: Arc::default(),
        logs,
        recording: Arc::default(),
        notes,
        devices,
        templates,
        active_template: Arc::new(Mutex::new(active_template)),
        tx,
    };

    let app = router(state.clone());

    let listener = tokio::net::TcpListener::bind(state.args.listen)
        .await
        .with_context(|| format!("绑定 {} 失败", state.args.listen))?;
    info!(
        health = format!("http://{}/healthz", state.args.listen),
        "HTTP/WS 服务已就绪"
    );

    if let Some(interface) = startup_interface {
        if let Err((_, message)) = can_link::change(&state, Some(interface)).await {
            warn!(%message, "启动时未连接 CAN，可在网页选择接口");
        }
    }
    if let Some(message) = serial_link::connect_at_startup(&state).await {
        warn!(%message, "启动时未连接 UART，可在网页选择串口");
    }
    let broadcaster = tokio::spawn(broadcaster(state.clone()));
    let result = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP 服务异常退出");

    state.control.lock().await.disconnect().await;
    broadcaster.abort();
    result
}

fn router(state: AppState) -> Router {
    Router::new()
        .route("/ws", get(ws_upgrade))
        .route("/ws/serial", get(serial_link::terminal))
        .route("/healthz", get(healthz))
        .route("/api/canopen/network", get(diagnostics::network))
        .route("/api/canopen/node/info", post(diagnostics::node_info))
        .route("/api/canopen/node/dictionary", get(devices::dictionary))
        .route("/api/canopen/node/note", put(diagnostics::set_note))
        .route("/api/devices", get(devices::list).post(devices::create))
        .route(
            "/api/devices/{id}",
            put(devices::update_device).delete(devices::remove_device),
        )
        .route(
            "/api/devices/archive",
            get(devices::export_archive).post(devices::import_archive),
        )
        .route("/api/devices/import", post(devices::import))
        .route("/api/devices/bind", post(devices::bind))
        .route("/api/devices/unbind", post(devices::unbind))
        .route("/api/devices/confirm", post(devices::confirm))
        .route("/api/canopen/nmt", post(commands::execute_nmt))
        .route("/api/canopen/sdo/read", post(diagnostics::read))
        .route("/api/canopen/sdo/write", post(diagnostics::write))
        .route("/api/canopen/tpdo", post(diagnostics::tpdo))
        .route("/api/canopen/rpdo", post(diagnostics::rpdo))
        .route("/api/canopen/tpdo/all", post(diagnostics::tpdo_all))
        .route("/api/canopen/tpdo/live", post(pdo_monitor::live))
        .route("/api/canopen/rpdo/all", post(diagnostics::rpdo_all))
        .route("/api/canopen/rpdo/preview", post(rpdo::preview))
        .route("/api/canopen/rpdo/send", post(rpdo::send_manual))
        .route(
            "/api/canopen/sync",
            get(commands::sync_status).post(commands::execute_sync),
        )
        .route("/api/commands/execute", post(commands::execute))
        .route("/api/can", get(can_link::status).put(can_link::configure))
        .route("/api/can/bitrate", put(can_link::configure_bitrate))
        .route(
            "/api/serial",
            get(serial_link::status).put(serial_link::configure),
        )
        .route("/api/logs", get(logbus::list))
        .route("/api/project", get(get_project).put(put_project))
        .route("/api/project/devices/status", get(devices::expected_status))
        .route("/api/templates", get(list_templates).post(create_template))
        .route(
            "/api/templates/{id}",
            get(get_template).put(save_template).delete(delete_template),
        )
        .route("/api/templates/{id}/default", post(set_default_template))
        .route("/api/templates/{id}/apply", post(apply_template))
        .route("/api/templates/{id}/export", get(export_template))
        .route("/api/sessions", get(history::list).delete(history::cleanup))
        .route("/api/sessions/{id}", delete(history::remove))
        .route("/api/sessions/{id}/view", get(history::view))
        .route("/api/sessions/{id}/csv", get(history::csv))
        .route("/api/sessions/{id}/export", get(history::export))
        // EDS 走 JSON、设备库走 zip；64 MiB 覆盖多个大 EDS 的归档。
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(state)
}

fn startup_snapshot(
    templates: &templates::Templates,
    stale_ms: u64,
) -> Result<(Snapshot, Option<String>)> {
    if let Some(id) = templates.default_id() {
        match templates
            .load(&id)
            .and_then(|config| Snapshot::new(Some(config), stale_ms))
        {
            Ok(snapshot) => return Ok((snapshot, Some(id))),
            Err(error) => {
                warn!(template = %id, %error, "默认模板加载失败，先进入演示模式；可在网页重新选择");
            }
        }
    } else {
        warn!("未设置默认模板，先进入演示模式；请在网页模板库选择并设为默认");
    }
    Ok((
        Snapshot::new(None, stale_ms).map_err(anyhow::Error::msg)?,
        None,
    ))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 采集任务：命中目标 COB-ID 就解码并更新快照。
///
/// 这是热路径，只做解码和一次短加锁，不做序列化、不做网络 IO。
async fn can_reader(
    state: AppState,
    socket: Arc<CanSocket>,
    mut recorder: Option<recording::Recorder>,
) {
    let cob_id = state.args.cob_id;
    let heartbeat_timeout = Duration::from_millis(state.args.heartbeat_timeout_ms);
    let stale_timeout = Duration::from_millis(state.args.stale_ms);
    loop {
        match socket.read_frame().await {
            Ok(frame) => {
                // P0 只处理标准数据帧，远程帧和错误帧忽略。
                let CanFrame::Data(data) = frame else {
                    continue;
                };
                if data.is_extended() {
                    continue;
                }
                if matches!(data.raw_id(), 0x080..=0x0ff | 0x581..=0x5ff | 0x701..=0x77f) {
                    if let Ok(mut monitor) = state.monitor.lock() {
                        monitor.receive(data.raw_id(), data.data(), heartbeat_timeout);
                    }
                }
                let Ok(mut snapshot) = state.snapshot.lock() else {
                    error!("快照锁中毒，采集任务退出");
                    return;
                };
                let time = (Instant::now(), now_ms());
                let ms = time.1;
                snapshot
                    .pdo_frames
                    .capture(data.raw_id(), data.data(), time);
                snapshot.bus_frames += 1;
                snapshot.last_bus_frame_ms = ms;
                let Snapshot {
                    plan,
                    channels,
                    last_frame_ms,
                    layout,
                    ..
                } = &mut *snapshot;
                let frame_plan = if let Some(plan) = plan {
                    let Some(frame_plan) = plan.get(&data.raw_id()) else {
                        continue;
                    };
                    Some(frame_plan)
                } else {
                    if data.raw_id() != cob_id {
                        continue;
                    }
                    None
                };
                if let Some(frame_plan) = frame_plan {
                    frame_plan.update(data.data(), channels, time, stale_timeout);
                    if let (Some(recorder), Some(layout)) = (&mut recorder, layout) {
                        if let Some(values) =
                            frame_plan.archive_values(&layout.slots, channels, time.0)
                        {
                            recorder.enqueue(recording::Sample {
                                layout: layout.clone(),
                                values,
                                received: time.0,
                                received_ms: ms,
                            });
                        }
                    }
                } else {
                    for (slot, value) in channels.iter_mut().zip(decode::f32_lanes(data.data())) {
                        slot.update(Some(f64::from(value)), time);
                    }
                }
                *last_frame_ms = ms;
                snapshot.frames += 1;
            }
            Err(err) => {
                error!(%err, "读取 CAN 帧失败，1 秒后重试");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

/// 推送任务：按 push_hz 广播最新快照。
///
/// 与采集解耦是关键——总线跑到 1000 帧/秒时，浏览器仍然只收 30 条/秒。
async fn broadcaster(state: AppState) {
    let mut ticker = tokio::time::interval(Duration::from_secs_f64(1.0 / state.args.push_hz));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    // 统计约每秒发一次，用 tick 计数近似，避免再起一个定时器。
    let ticks_per_stat = state.args.push_hz.max(1.0).round() as u64;
    let mut tick = 0u64;
    let mut stat_clock = Instant::now();
    let mut stat_frames = 0u64;
    let mut stat_revision = 0u64;

    loop {
        ticker.tick().await;
        // 没有订阅者时不序列化，省掉空转开销。
        if state.tx.receiver_count() == 0 {
            continue;
        }

        let Ok(snapshot) = state.snapshot.lock() else {
            error!("快照锁中毒，推送任务退出");
            return;
        };
        if let Ok(text) = serde_json::to_string(&current_batch(&state, &snapshot)) {
            let _ = state.tx.send(text);
        }
        if stat_revision != snapshot.revision {
            stat_revision = snapshot.revision;
            stat_frames = snapshot.frames;
            stat_clock = Instant::now();
            tick = 0;
        }
        tick += 1;
        if tick < ticks_per_stat {
            continue;
        }
        tick = 0;
        let Some(recording) = recording_status(&state, &snapshot) else {
            continue;
        };
        let frames = snapshot.frames;
        let hz = frames.saturating_sub(stat_frames) as f64
            / stat_clock.elapsed().as_secs_f64().max(f64::EPSILON);
        stat_clock = Instant::now();
        stat_frames = frames;
        let stats = Stats {
            kind: "stats",
            revision: snapshot.revision,
            frames,
            hz,
            recording,
        };
        if let Ok(text) = serde_json::to_string(&stats) {
            let _ = state.tx.send(text);
        }
    }
}

fn recording_status(state: &AppState, snapshot: &Snapshot) -> Option<RecordingStatus> {
    if state.record_dir.is_none() {
        return Some(RecordingStatus::Disabled);
    }
    let error_status = |message| Some(RecordingStatus::Failed { message });
    // 创建会话和清理历史会短暂持有此锁，跳过本次状态推送，避免阻塞 CAN 采样。
    let recorder = match state.recording.try_lock() {
        Ok(recorder) => recorder,
        Err(TryLockError::WouldBlock) => return None,
        Err(TryLockError::Poisoned(_)) => return error_status("录制状态不可用".into()),
    };
    if let Some(message) = &recorder.error {
        return error_status(message.clone());
    }
    if snapshot.interface.is_none() {
        return Some(RecordingStatus::WaitingForCan);
    }
    Some(match &snapshot.layout {
        None => RecordingStatus::WaitingForSignals,
        Some(layout) if recorder.recording_layout(layout) => RecordingStatus::Recording,
        Some(_) => RecordingStatus::WaitingForData,
    })
}

fn current_batch(state: &AppState, snapshot: &Snapshot) -> Batch {
    let now = Instant::now();
    let timeout = Duration::from_millis(state.args.stale_ms);
    Batch {
        kind: "batch",
        revision: snapshot.revision,
        time_ms: state.t0_ms + state.started.elapsed().as_millis() as u64,
        values: snapshot
            .channels
            .iter()
            .map(|channel| channel.current(now, timeout))
            .collect(),
        last_valid_ms: snapshot
            .channels
            .iter()
            .map(Channel::last_valid_ms)
            .collect(),
        aggregates: snapshot
            .channels
            .iter()
            .map(|channel| channel.aggregates().to_vec())
            .collect(),
    }
}

async fn ws_upgrade(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| handle_ws(socket, state))
}

async fn handle_ws(socket: WebSocket, state: AppState) {
    let (mut sink, mut stream) = socket.split();
    let (mut rx, hello, initial) = {
        let Ok(snapshot) = state.snapshot.lock() else {
            return;
        };
        (
            state.tx.subscribe(),
            snapshot.hello(&state),
            current_batch(&state, &snapshot),
        )
    };

    let send = async {
        sink.send(Message::Text(serde_json::to_string(&hello)?.into()))
            .await?;
        sink.send(Message::Text(serde_json::to_string(&initial)?.into()))
            .await?;

        loop {
            match rx.recv().await {
                Ok(text) => sink.send(Message::Text(text.into())).await?,
                // 积压中可能有工程切换消息，重连以重新同步信号定义。
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    warn!(skipped, "WebSocket 客户端落后，关闭连接以重新同步");
                    break;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
        Ok::<(), anyhow::Error>(())
    };

    // 接收侧 P0 只做关闭处理，不接受前端下行控制消息（指令下发是 P3 的事）。
    let recv = async {
        while let Some(msg) = stream.next().await {
            match msg {
                Ok(Message::Close(_)) | Err(_) => break,
                // axum 自动回 Pong，这里不需要处理。
                Ok(_) => {}
            }
        }
    };

    tokio::select! {
        result = send => {
            if let Err(err) = result {
                info!(%err, "WebSocket 连接结束");
            }
        }
        _ = recv => {}
    }
}

async fn healthz(State(state): State<AppState>) -> impl IntoResponse {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Health {
        interface: Option<String>,
        cob_id: Option<String>,
        push_hz: f64,
        frames: u64,
        signals: usize,
        uptime_s: u64,
        last_frame_ms: u64,
        clients: usize,
    }
    let snapshot = state.snapshot.lock().expect("快照锁中毒");
    Json(Health {
        interface: snapshot.interface.clone(),
        cob_id: snapshot
            .project
            .is_none()
            .then(|| format!("{:#05X}", state.args.cob_id)),
        push_hz: state.args.push_hz,
        frames: snapshot.frames,
        signals: snapshot.signals.len(),
        uptime_s: state.started.elapsed().as_secs(),
        last_frame_ms: snapshot.last_frame_ms,
        clients: state.tx.receiver_count(),
    })
}

async fn get_project(
    State(state): State<AppState>,
) -> Result<Json<Option<Arc<ProjectConfig>>>, StatusCode> {
    let snapshot = state
        .snapshot
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(snapshot.project.clone()))
}

/// 把一份工程切到运行时：校验、替换快照、保留连接状态、通知所有页面。
async fn apply_project(
    state: &AppState,
    config: ProjectConfig,
) -> Result<Arc<ProjectConfig>, (StatusCode, String)> {
    let mut next = Snapshot::new(Some(config), state.args.stale_ms)
        .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    let project = next.project.clone().expect("工程已加载");
    let internal = |error: &str| (StatusCode::INTERNAL_SERVER_ERROR, error.to_owned());
    let mut control = state.control.lock().await;
    control.stop().await;
    let mut snapshot = state.snapshot.lock().map_err(|_| internal("快照锁中毒"))?;
    next.revision = snapshot.revision + 1;
    next.interface = snapshot.interface.clone();
    next.frames = snapshot.frames;
    next.bus_frames = snapshot.bus_frames;
    next.last_bus_frame_ms = snapshot.last_bus_frame_ms;
    let interface = next.interface.clone();
    let hello =
        serde_json::to_string(&next.hello(state)).map_err(|error| internal(&error.to_string()))?;
    std::mem::swap(&mut next.pdo_frames, &mut snapshot.pdo_frames);
    *snapshot = next;
    let _ = state.tx.send(hello);
    drop(snapshot);
    // 模板里的 devices 段同步到设备库；缺失的设备只记日志，不阻止切换。
    state
        .devices
        .sync_template(interface.as_deref(), &project.devices);
    Ok(project)
}

async fn put_project(
    State(state): State<AppState>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<Arc<ProjectConfig>>, (StatusCode, String)> {
    if !state.args.listen.ip().is_loopback() {
        return Err((StatusCode::FORBIDDEN, "请通过本机监听地址修改工程".into()));
    }
    let config = ProjectConfig::from_value(body)
        .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    let project = apply_project(&state, config).await?;
    info!(project = %project.name, "应用工程");
    // 自定义应用的工程不属于模板库里的任何文件。
    *state
        .active_template
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    Ok(Json(project))
}

async fn list_templates(
    State(state): State<AppState>,
) -> Result<Json<Vec<templates::TemplateInfo>>, (StatusCode, String)> {
    let active = state
        .active_template
        .lock()
        .ok()
        .and_then(|guard| guard.clone());
    let templates = state.templates.clone();
    let default = templates.default_id();
    let mut items = tokio::task::spawn_blocking(move || templates.list(default.as_deref()))
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("读取模板目录失败：{error}"),
            )
        })?
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("读取模板目录失败：{error}"),
            )
        })?;
    for item in &mut items {
        item.active = active.as_deref() == Some(item.id.as_str());
    }
    Ok(Json(items))
}

async fn apply_template(
    State(state): State<AppState>,
    RoutePath(id): RoutePath<String>,
) -> Result<Json<Arc<ProjectConfig>>, (StatusCode, String)> {
    if !state.args.listen.ip().is_loopback() {
        return Err((StatusCode::FORBIDDEN, "请通过本机监听地址应用模板".into()));
    }
    let config = state
        .templates
        .load(&id)
        .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    let project = apply_project(&state, config).await?;
    *state
        .active_template
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(id.clone());
    info!(template = %id, project = %project.name, "应用模板");
    Ok(Json(project))
}

async fn export_template(
    State(state): State<AppState>,
    RoutePath(id): RoutePath<String>,
) -> Result<Response, (StatusCode, String)> {
    let path = state
        .templates
        .path(&id)
        .map_err(|error| (StatusCode::BAD_REQUEST, error))?;
    let text = tokio::fs::read_to_string(&path).await.map_err(|error| {
        let code = if error.kind() == std::io::ErrorKind::NotFound {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::INTERNAL_SERVER_ERROR
        };
        (code, format!("读取模板失败：{error}"))
    })?;
    let disposition = axum::http::HeaderValue::from_str(&format!("attachment; filename=\"{id}\""))
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "无效的模板文件名".into()))?;
    Ok((
        [
            (
                axum::http::header::CONTENT_TYPE,
                axum::http::HeaderValue::from_static("application/json; charset=utf-8"),
            ),
            (axum::http::header::CONTENT_DISPOSITION, disposition),
        ],
        text,
    )
        .into_response())
}

async fn get_template(
    State(state): State<AppState>,
    RoutePath(id): RoutePath<String>,
) -> Result<Json<ProjectConfig>, (StatusCode, String)> {
    let project = state
        .templates
        .load(&id)
        .map_err(|error| (StatusCode::NOT_FOUND, error))?;
    Ok(Json(project))
}

#[derive(Deserialize)]
pub struct CreateTemplate {
    name: String,
    /// 导入时带上工程内容；新建空白模板时省略。
    #[serde(default)]
    project: Option<serde_json::Value>,
}

#[derive(Serialize)]
pub struct CreatedTemplate {
    id: String,
}

async fn create_template(
    State(state): State<AppState>,
    Json(request): Json<CreateTemplate>,
) -> Result<Json<CreatedTemplate>, (StatusCode, String)> {
    if !state.args.listen.ip().is_loopback() {
        return Err((StatusCode::FORBIDDEN, "请通过本机监听地址新建模板".into()));
    }
    let project = request
        .project
        .map(ProjectConfig::from_value)
        .transpose()
        .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    let templates = state.templates.clone();
    let name = request.name;
    let (id, project) = tokio::task::spawn_blocking(move || templates.create(&name, project))
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("新建模板失败：{error}"),
            )
        })?
        .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    info!(template = %id, project = %project.name, "新建模板");
    Ok(Json(CreatedTemplate { id }))
}

async fn save_template(
    State(state): State<AppState>,
    RoutePath(id): RoutePath<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !state.args.listen.ip().is_loopback() {
        return Err((StatusCode::FORBIDDEN, "请通过本机监听地址保存模板".into()));
    }
    let project = ProjectConfig::from_value(body)
        .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    let templates = state.templates.clone();
    tokio::task::spawn_blocking(move || templates.save(&id, &project))
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("保存模板失败：{error}"),
            )
        })?
        .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    Ok(StatusCode::NO_CONTENT)
}

/// 删除模板文件。若它正被使用或作为默认模板，同时清掉对应标记；
/// 运行中的工程在内存里不受影响。
async fn delete_template(
    State(state): State<AppState>,
    RoutePath(id): RoutePath<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !state.args.listen.ip().is_loopback() {
        return Err((StatusCode::FORBIDDEN, "请通过本机监听地址删除模板".into()));
    }
    let templates = state.templates.clone();
    let was_default = templates.default_id().as_deref() == Some(id.as_str());
    let target = id.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let path = templates.path(&target)?;
        if !path.is_file() {
            return Err("模板不存在".into());
        }
        std::fs::remove_file(&path).map_err(|error| format!("删除模板失败：{error}"))?;
        if was_default {
            templates.clear_default()?;
        }
        Ok(())
    })
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("删除模板失败：{error}"),
        )
    })?
    .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    {
        let mut active = state
            .active_template
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if active.as_deref() == Some(id.as_str()) {
            *active = None;
        }
    }
    info!(template = %id, "删除模板");
    Ok(StatusCode::NO_CONTENT)
}

/// 只记录“下次启动加载哪个模板”，不动模板内容。
async fn set_default_template(
    State(state): State<AppState>,
    RoutePath(id): RoutePath<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !state.args.listen.ip().is_loopback() {
        return Err((
            StatusCode::FORBIDDEN,
            "请通过本机监听地址设置默认模板".into(),
        ));
    }
    let templates = state.templates.clone();
    let target = id.clone();
    tokio::task::spawn_blocking(move || templates.set_default(&target))
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("设置默认模板失败：{error}"),
            )
        })?
        .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    info!(template = %id, "设置默认模板");
    Ok(StatusCode::NO_CONTENT)
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            error!(%err, "安装 Ctrl+C 处理器失败");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => {
                error!(%err, "安装 SIGTERM 处理器失败");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}
