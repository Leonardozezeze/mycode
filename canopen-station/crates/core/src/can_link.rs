use std::{fs, io, path::Path, sync::Arc};

use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use socketcan::{
    nl::{CanState, Mtu},
    tokio::CanSocket,
    CanInterface, SocketOptions,
};
use tokio::task::JoinHandle;
use tracing::info;

use crate::{can_reader, recording::Recorder, AppState, Channel};

type ApiError = (StatusCode, String);

pub struct Connection {
    pub socket: Arc<CanSocket>,
    reader: JoinHandle<()>,
}

impl Connection {
    pub async fn stop(self) {
        self.reader.abort();
        let _ = self.reader.await;
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Interface {
    name: String,
    up: bool,
    virtual_can: bool,
    fd: bool,
    bitrate: Option<u32>,
    bus_state: Option<&'static str>,
}

fn read_interface(name: &str) -> Option<Interface> {
    if name.is_empty()
        || name.len() > 15
        || Path::new(name).file_name()?.to_str()? != name
        || name.contains('\0')
    {
        return None;
    }
    let path = Path::new("/sys/class/net").join(name);
    if fs::read_to_string(path.join("type")).ok()?.trim() != "280" {
        return None;
    }
    let flags = fs::read_to_string(path.join("flags")).ok()?;
    let flags = u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16).ok()?;
    let params = CanInterface::open(name)
        .and_then(|interface| interface.details())
        .ok();
    let virtual_can = path
        .canonicalize()
        .is_ok_and(|path| path.starts_with("/sys/devices/virtual/net"));
    let bus_state =
        params
            .as_ref()
            .and_then(|details| details.can.state)
            .map(|state| match state {
                CanState::ErrorActive => "error-active",
                CanState::ErrorWarning => "error-warning",
                CanState::ErrorPassive => "error-passive",
                CanState::BusOff => "bus-off",
                CanState::Stopped => "stopped",
                CanState::Sleeping => "sleeping",
            });
    Some(Interface {
        name: name.to_owned(),
        up: flags & 1 != 0,
        virtual_can,
        fd: params
            .as_ref()
            .is_some_and(|details| details.mtu == Some(Mtu::Fd)),
        bitrate: params
            .and_then(|details| details.can.bit_timing.map(|timing| timing.bitrate))
            .filter(|bitrate| *bitrate != 0),
        bus_state,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CanStatus {
    interface: Option<String>,
    frames: u64,
    last_frame_ms: u64,
    interfaces: Vec<Interface>,
    editable: bool,
    bitrate_editable: bool,
}

pub async fn status(State(state): State<AppState>) -> Result<Json<CanStatus>, ApiError> {
    let interfaces = tokio::task::spawn_blocking(|| {
        let Ok(entries) = fs::read_dir("/sys/class/net") else {
            return Vec::new();
        };
        let mut interfaces: Vec<_> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter_map(|name| read_interface(&name))
            .collect();
        interfaces.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        interfaces
    })
    .await
    .map_err(|_| internal("无法读取 CAN 接口"))?;
    let snapshot = state
        .snapshot
        .lock()
        .map_err(|_| internal("采集状态不可用"))?;
    Ok(Json(CanStatus {
        interface: snapshot.interface.clone(),
        frames: snapshot.bus_frames,
        last_frame_ms: snapshot.last_bus_frame_ms,
        interfaces,
        editable: state.args.listen.ip().is_loopback(),
        bitrate_editable: state.args.listen.ip().is_loopback() && has_net_admin(),
    }))
}

#[derive(Deserialize)]
pub struct Request {
    #[serde(deserialize_with = "Option::deserialize")]
    interface: Option<String>,
}

pub async fn configure(
    State(state): State<AppState>,
    Json(request): Json<Request>,
) -> Result<StatusCode, ApiError> {
    if !state.args.listen.ip().is_loopback() {
        return Err((
            StatusCode::FORBIDDEN,
            "请通过本机监听地址修改 CAN 连接".into(),
        ));
    }
    // 请求结束也要完成已经开始的断开和收尾。
    tokio::spawn(async move { change(&state, request.interface).await })
        .await
        .map_err(|_| internal("CAN 切换任务异常"))??;
    Ok(StatusCode::NO_CONTENT)
}

fn internal(message: &str) -> ApiError {
    (StatusCode::INTERNAL_SERVER_ERROR, message.into())
}

pub async fn change(state: &AppState, interface: Option<String>) -> Result<(), ApiError> {
    let mut control = state.control.try_lock().map_err(|_| {
        (
            StatusCode::CONFLICT,
            "有 CAN 操作正在执行，请稍后再试".into(),
        )
    })?;
    if interface.is_none() && control.link.is_none() {
        return Ok(());
    }

    // 新接口打开失败时，保留原连接和录制。
    let next = if let Some(name) = &interface {
        let path = name.clone();
        let details = tokio::task::spawn_blocking(move || read_interface(&path))
            .await
            .map_err(|_| internal("无法读取 CAN 接口"))?
            .ok_or((StatusCode::NOT_FOUND, "未找到该 SocketCAN 接口".into()))?;
        if !details.up {
            return Err((StatusCode::CONFLICT, format!("接口 {name} 尚未启用")));
        }
        let socket = CanSocket::open(name)
            .map_err(|error| (StatusCode::BAD_GATEWAY, format!("无法打开 {name}：{error}")))?;
        // 读取同一套接字上的外部 SYNC 时应排除本服务刚发送的帧。
        socket.set_recv_own_msgs(false).map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("无法配置 CAN 接收：{error}"),
            )
        })?;
        Some(Arc::new(socket))
    } else {
        None
    };
    control.disconnect().await;
    if let Ok(mut recording) = state.recording.lock() {
        *recording = Default::default();
    }
    match &interface {
        Some(name) => info!(interface = %name, "CAN 采集已连接"),
        None => info!("CAN 采集已断开"),
    }
    *state
        .monitor
        .lock()
        .map_err(|_| internal("诊断状态不可用"))? = Default::default();
    let (connected, template_devices) = {
        let mut snapshot = state
            .snapshot
            .lock()
            .map_err(|_| internal("采集状态不可用"))?;
        snapshot.interface = interface;
        snapshot.frames = 0;
        snapshot.bus_frames = 0;
        snapshot.pdo_frames.clear();
        snapshot.last_frame_ms = 0;
        snapshot.last_bus_frame_ms = 0;
        snapshot.channels.fill_with(Channel::default);
        snapshot.revision += 1;
        let hello = serde_json::to_string(&snapshot.hello(state))
            .map_err(|_| internal("无法更新连接状态"))?;
        let _ = state.tx.send(hello);
        let connected = snapshot.interface.clone();
        let devices = snapshot
            .project
            .as_ref()
            .map(|project| project.devices.clone())
            .unwrap_or_default();
        (connected, devices)
    };
    // 默认模板在启动时加载，但那时还没有 CAN 接口；连接后补一次设备绑定。
    state
        .devices
        .sync_template(connected.as_deref(), &template_devices);
    if let Some(socket) = next {
        let recorder = state.record_dir.as_ref().and_then(|directory| {
            Recorder::start_for_connection(directory, state.recording.clone())
        });
        let reader = tokio::spawn(can_reader(state.clone(), socket.clone(), recorder));
        control.link = Some(Connection { socket, reader });
    }
    Ok(())
}

fn has_net_admin() -> bool {
    // Linux CAP_NET_ADMIN = 12. 内核执行 netlink 操作时仍会检查权限。
    fs::read_to_string("/proc/self/status")
        .ok()
        .is_some_and(|status| {
            status
                .lines()
                .find_map(|line| line.strip_prefix("CapEff:"))
                .and_then(|hex| u64::from_str_radix(hex.trim(), 16).ok())
                .is_some_and(|capabilities| capabilities & (1 << 12) != 0)
        })
}

#[derive(Deserialize)]
pub struct BitrateRequest {
    interface: String,
    bitrate: u32,
    #[serde(default)]
    confirmed: bool,
}

#[derive(Serialize)]
pub struct BitrateOutcome {
    interface: String,
    bitrate: Option<u32>,
    up: bool,
}

pub async fn configure_bitrate(
    State(state): State<AppState>,
    Json(request): Json<BitrateRequest>,
) -> Result<Json<BitrateOutcome>, ApiError> {
    if !state.args.listen.ip().is_loopback() {
        return Err((StatusCode::FORBIDDEN, "请通过本机监听地址配置波特率".into()));
    }
    if !(1..=1_000_000).contains(&request.bitrate) {
        return Err((
            StatusCode::BAD_REQUEST,
            "经典 CAN 波特率需在 1–1000000 bit/s 之间".into(),
        ));
    }
    if !request.confirmed {
        return Err((
            StatusCode::PRECONDITION_FAILED,
            "请确认目标接口和波特率".into(),
        ));
    }
    // 请求取消后仍恢复接口的原启用状态，并保持与 CAN 操作的互斥。
    tokio::spawn(async move {
        let _control = state
            .control
            .try_lock()
            .map_err(|_| (StatusCode::CONFLICT, "有 CAN 操作正在执行".into()))?;
        let in_use = state
            .snapshot
            .lock()
            .map_err(|_| internal("采集状态不可用"))?
            .interface
            .as_deref()
            == Some(request.interface.as_str());
        if in_use {
            return Err((StatusCode::CONFLICT, "请先断开正在采集的 CAN 接口".into()));
        }
        tokio::task::spawn_blocking(move || set_kernel_bitrate(request))
            .await
            .map_err(|_| internal("CAN 波特率配置任务异常"))?
    })
    .await
    .map_err(|_| internal("CAN 波特率配置任务异常"))?
    .map(Json)
}

fn set_kernel_bitrate(request: BitrateRequest) -> Result<BitrateOutcome, ApiError> {
    let name = request.interface;
    let previous =
        read_interface(&name).ok_or((StatusCode::NOT_FOUND, "未找到该 SocketCAN 接口".into()))?;
    if previous.virtual_can || previous.fd {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            "只支持配置实体经典 CAN 接口的波特率".into(),
        ));
    }
    if !has_net_admin() {
        return Err((
            StatusCode::FORBIDDEN,
            "采集服务缺少 CAP_NET_ADMIN，无法设置波特率".into(),
        ));
    }
    if previous.bitrate != Some(request.bitrate) {
        let device =
            CanInterface::open(&name).map_err(|error| netlink_error("打开 CAN 接口", error))?;
        change_timing(previous.up, |step| match step {
            TimingStep::Down => device.bring_down(),
            TimingStep::Set => device.set_bitrate(request.bitrate, None),
            TimingStep::Up => device.bring_up(),
        })?;
    }
    let current = read_interface(&name).ok_or((
        StatusCode::BAD_GATEWAY,
        "配置已提交，无法读取接口的当前状态".into(),
    ))?;
    Ok(BitrateOutcome {
        interface: name,
        bitrate: current.bitrate,
        up: current.up,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimingStep {
    Down,
    Set,
    Up,
}

fn change_timing(
    was_up: bool,
    mut perform: impl FnMut(TimingStep) -> socketcan::Result<()>,
) -> Result<(), ApiError> {
    if was_up {
        perform(TimingStep::Down).map_err(|error| netlink_error("停用 CAN 接口", error))?;
    }
    let set = perform(TimingStep::Set).map_err(|error| netlink_error("设置波特率", error));
    if was_up {
        if let Err(error) = perform(TimingStep::Up) {
            let (_, restore) = netlink_error("重新启用 CAN 接口", error);
            let detail = match set {
                Ok(()) => format!("波特率写入成功，但{restore}。请刷新面板核对接口状态。"),
                Err((_, message)) => format!("{message}，且{restore}。请刷新面板核对接口状态。"),
            };
            return Err((StatusCode::BAD_GATEWAY, detail));
        }
    }
    set
}

fn netlink_error(action: &str, error: socketcan::Error) -> ApiError {
    let kind = match &error {
        socketcan::Error::Io(io_error) => Some(io_error.kind()),
        socketcan::Error::Nl(netlink) => netlink.io_kind(),
        _ => None,
    };
    if kind == Some(io::ErrorKind::PermissionDenied) {
        return (
            StatusCode::FORBIDDEN,
            format!("{action}失败：Linux 拒绝网络管理操作，请检查 CAP_NET_ADMIN"),
        );
    }
    (StatusCode::BAD_GATEWAY, format!("{action}失败：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_up_interface_after_bitrate_write_rejection() {
        let mut steps = Vec::new();
        let result = change_timing(true, |step| {
            steps.push(step);
            if step == TimingStep::Set {
                Err(io::Error::new(io::ErrorKind::InvalidInput, "unsupported bitrate").into())
            } else {
                Ok(())
            }
        });
        assert_eq!(steps, [TimingStep::Down, TimingStep::Set, TimingStep::Up]);
        assert!(result.unwrap_err().1.contains("设置波特率失败"));
    }

    #[test]
    fn keeps_initially_disabled_interface_disabled() {
        let mut steps = Vec::new();
        change_timing(false, |step| {
            steps.push(step);
            Ok(())
        })
        .unwrap();
        assert_eq!(steps, [TimingStep::Set]);
    }

    #[test]
    fn reports_when_new_bitrate_was_written_but_interface_could_not_be_reenabled() {
        let result = change_timing(true, |step| {
            if step == TimingStep::Up {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied").into())
            } else {
                Ok(())
            }
        });
        assert!(result.unwrap_err().1.contains("波特率写入成功"));
    }
}
