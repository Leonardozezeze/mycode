//! 控制台 UART。
//!
//! 设备侧（embassy shell）的文本/HEX 指令走串口，不挂 CANopen。
//! 这里只负责**打开/关闭和发送**；串口接收（把设备上报解析成信号）
//! 需要时再单独加，别把解析逻辑混进发送路径。
//!
//! 串口打开/写入是阻塞系统调用，全部丢进 `spawn_blocking`，
//! 避免总线高频时把 tokio 的工作线程卡住。

use std::{
    io::Write,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use serialport::{SerialPort, SerialPortInfo, SerialPortType};

use crate::AppState;

type ApiError = (StatusCode, String);

const DEFAULT_BAUD: u32 = 115_200;

struct Open {
    name: String,
    baud: u32,
    port: Box<dyn SerialPort>,
}

/// 一个进程只占一条控制台串口。
#[derive(Default)]
pub struct SerialLink {
    inner: Mutex<Option<Open>>,
}

impl SerialLink {
    fn connected(&self) -> bool {
        self.inner
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }

    fn describe(&self) -> (Option<String>, Option<u32>) {
        match self.inner.lock() {
            Ok(guard) => guard
                .as_ref()
                .map(|open| (Some(open.name.clone()), Some(open.baud)))
                .unwrap_or((None, None)),
            Err(_) => (None, None),
        }
    }

    fn replace(&self, next: Option<Open>) {
        if let Ok(mut guard) = self.inner.lock() {
            // 旧串口在这里被 drop，close(2) 由内核完成。
            *guard = next;
        }
    }
}

fn open_port(name: &str, baud: u32) -> Result<Open, String> {
    serialport::new(name, baud)
        .data_bits(serialport::DataBits::Eight)
        .parity(serialport::Parity::None)
        .stop_bits(serialport::StopBits::One)
        .flow_control(serialport::FlowControl::None)
        .timeout(Duration::from_millis(500))
        .open()
        .map(|port| Open {
            name: name.to_owned(),
            baud,
            port,
        })
        .map_err(|error| format!("打开 {name} 失败：{error}"))
}

fn describe_port(info: &SerialPortInfo) -> String {
    match &info.port_type {
        SerialPortType::UsbPort(usb) => usb
            .product
            .clone()
            .or_else(|| usb.manufacturer.clone())
            .unwrap_or_else(|| "USB 串口".into()),
        SerialPortType::PciPort => "PCI 串口".into(),
        SerialPortType::BluetoothPort => "蓝牙串口".into(),
        SerialPortType::Unknown => "串口".into(),
    }
}

#[derive(Serialize)]
pub struct PortEntry {
    path: String,
    description: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkStatus {
    port: Option<String>,
    baud: Option<u32>,
    connected: bool,
    /// 只有本机监听时才允许网页改连接（与 CAN 面板同一套权限边界）。
    editable: bool,
    ports: Vec<PortEntry>,
}

async fn snapshot(state: &AppState) -> LinkStatus {
    let (port, baud) = state.serial.describe();
    let ports = tokio::task::spawn_blocking(|| {
        serialport::available_ports()
            .unwrap_or_default()
            .into_iter()
            .map(|info| PortEntry {
                description: describe_port(&info),
                path: info.port_name,
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    LinkStatus {
        connected: state.serial.connected(),
        port,
        baud,
        editable: state.args.listen.ip().is_loopback(),
        ports,
    }
}

pub async fn status(State(state): State<AppState>) -> Json<LinkStatus> {
    Json(snapshot(&state).await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Configure {
    /// `null` 表示断开。
    port: Option<String>,
    baud: Option<u32>,
}

pub async fn configure(
    State(state): State<AppState>,
    Json(request): Json<Configure>,
) -> Result<Json<LinkStatus>, ApiError> {
    if !state.args.listen.ip().is_loopback() {
        return Err((StatusCode::FORBIDDEN, "请通过本机监听地址修改 UART".into()));
    }
    match request.port {
        None => {
            state.serial.replace(None);
            tracing::info!("UART 已断开");
        }
        Some(name) => {
            let name = name.trim().to_owned();
            if name.is_empty() {
                return Err((StatusCode::UNPROCESSABLE_ENTITY, "串口路径不能为空".into()));
            }
            let baud = request.baud.unwrap_or(DEFAULT_BAUD);
            if baud == 0 {
                return Err((StatusCode::UNPROCESSABLE_ENTITY, "波特率必须大于 0".into()));
            }
            let target = name.clone();
            let open = tokio::task::spawn_blocking(move || open_port(&target, baud))
                .await
                .map_err(|error| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("串口任务失败：{error}"),
                    )
                })?
                .map_err(|message| (StatusCode::UNPROCESSABLE_ENTITY, message))?;
            state.serial.replace(Some(open));
            tracing::info!(port = %name, baud, "UART 已连接");
        }
    }
    Ok(Json(snapshot(&state).await))
}

/// 供快捷指令调用：把原始字节写进控制台串口。
pub async fn send(link: &Arc<SerialLink>, bytes: Vec<u8>) -> Result<usize, String> {
    if !link.connected() {
        return Err("UART 未连接，请先在「通信配置」选择串口".into());
    }
    let link = link.clone();
    let len = bytes.len();
    tokio::task::spawn_blocking(move || {
        let mut guard = link
            .inner
            .lock()
            .map_err(|_| "UART 状态锁中毒".to_string())?;
        let open = guard.as_mut().ok_or_else(|| "UART 未连接".to_string())?;
        open.port
            .write_all(&bytes)
            .map_err(|error| format!("UART 发送失败：{error}"))?;
        open.port
            .flush()
            .map_err(|error| format!("UART 刷新失败：{error}"))?;
        Ok(len)
    })
    .await
    .map_err(|error| format!("UART 发送任务失败：{error}"))?
}

/// 启动时按 `--serial` 连接；失败不阻止服务启动。
pub async fn connect_at_startup(state: &AppState) -> Option<String> {
    let name = state.args.serial.as_ref()?.to_string_lossy().into_owned();
    let baud = state.args.baud;
    match tokio::task::spawn_blocking(move || open_port(&name, baud)).await {
        Ok(Ok(open)) => {
            let port = open.name.clone();
            let baud = open.baud;
            state.serial.replace(Some(open));
            tracing::info!(port = %port, baud, "UART 已连接");
            None
        }
        Ok(Err(message)) => Some(message),
        Err(error) => Some(format!("串口任务失败：{error}")),
    }
}
