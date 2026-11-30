//! 控制台 UART。
//!
//! 控制台终端和 UART 快捷指令共用一个串口。阻塞 I/O 由串口线程处理。

use std::{
    collections::VecDeque,
    io,
    net::IpAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
    thread,
    time::Duration,
};

use axum::{
    body::Bytes,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{header, HeaderMap, StatusCode, Uri},
    response::Response,
    Json,
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serialport::{SerialPort, SerialPortInfo, SerialPortType};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::AppState;

type ApiError = (StatusCode, String);

const DEFAULT_BAUD: u32 = 115_200;
const READ_TIMEOUT: Duration = Duration::from_millis(25);
const WRITE_TIMEOUT: Duration = Duration::from_millis(500);
const TERMINAL_HISTORY: usize = 64 * 1024;
const TERMINAL_INPUT: usize = 4096;

struct WriteRequest {
    bytes: Bytes,
    flush: bool,
    reply: oneshot::Sender<Result<usize, String>>,
}

struct Output {
    history: VecDeque<u8>,
    events: broadcast::Sender<Bytes>,
}

struct Connection {
    name: String,
    baud: u32,
    writes: mpsc::Sender<WriteRequest>,
    output: Mutex<Output>,
}

impl Connection {
    fn receive(&self, data: &[u8]) {
        let mut output = self.output.lock().unwrap();
        let discard = (output.history.len() + data.len()).saturating_sub(TERMINAL_HISTORY);
        output.history.drain(..discard);
        output.history.extend(data);
        let _ = output.events.send(Bytes::copy_from_slice(data));
    }

    fn subscribe(&self) -> (Bytes, broadcast::Receiver<Bytes>) {
        let output = self.output.lock().unwrap();
        let history = output.history.iter().copied().collect::<Vec<_>>();
        (history.into(), output.events.subscribe())
    }

    async fn send(&self, bytes: Bytes, flush: bool) -> Result<usize, String> {
        let (reply, result) = oneshot::channel();
        self.writes
            .try_send(WriteRequest {
                bytes,
                flush,
                reply,
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => "UART 发送队列已满".to_string(),
                mpsc::error::TrySendError::Closed(_) => "UART 已断开".to_string(),
            })?;
        result.await.map_err(|_| "UART 已断开".to_string())?
    }
}

struct Worker {
    connection: Arc<Connection>,
    stop: Arc<AtomicBool>,
    task: Option<thread::JoinHandle<()>>,
}

impl Worker {
    fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Default)]
struct ConnectionState {
    connection: Option<Arc<Connection>>,
    error: Option<String>,
}

/// 一个进程只占一条控制台串口。
pub struct SerialLink {
    state: watch::Sender<ConnectionState>,
    worker: Mutex<Option<Worker>>,
}

impl Default for SerialLink {
    fn default() -> Self {
        Self {
            state: watch::Sender::new(ConnectionState::default()),
            worker: Mutex::new(None),
        }
    }
}

impl SerialLink {
    fn connection(&self) -> Option<Arc<Connection>> {
        self.state.borrow().connection.clone()
    }

    fn stop(&self, worker: &mut Option<Worker>) {
        if let Some(active) = worker.take() {
            self.state.send_replace(ConnectionState::default());
            active.stop();
        }
    }

    fn configure(self: &Arc<Self>, target: Option<(String, u32)>) -> Result<(), String> {
        let mut worker = self
            .worker
            .lock()
            .map_err(|_| "UART 状态不可用".to_string())?;
        let Some((name, baud)) = target else {
            self.stop(&mut worker);
            tracing::info!("UART 已断开");
            return Ok(());
        };
        // 同一个端口是独占的。切换到其他端口时先打开新端口，失败仍保留当前连接。
        if worker
            .as_ref()
            .is_some_and(|active| active.connection.name == name)
        {
            self.stop(&mut worker);
        }
        let port = open_port(&name, baud)?;
        self.stop(&mut worker);
        *worker = Some(self.start_worker(name, baud, port)?);
        Ok(())
    }

    fn start_worker(
        self: &Arc<Self>,
        name: String,
        baud: u32,
        port: Box<dyn SerialPort>,
    ) -> Result<Worker, String> {
        let (writes, requests) = mpsc::channel(32);
        let connection = Arc::new(Connection {
            name,
            baud,
            writes,
            output: Mutex::new(Output {
                history: VecDeque::new(),
                events: broadcast::channel(128).0,
            }),
        });
        let stop = Arc::new(AtomicBool::new(false));
        self.state.send_replace(ConnectionState {
            connection: Some(connection.clone()),
            error: None,
        });
        let link = Arc::downgrade(self);
        let active = connection.clone();
        let stop_flag = stop.clone();
        let task = thread::Builder::new()
            .name("station-uart".into())
            .spawn(move || {
                serial_worker(port, requests, &active, &stop_flag, link);
            })
            .map_err(|error| {
                let message = format!("启动 UART 线程失败：{error}");
                self.state.send_replace(ConnectionState {
                    connection: None,
                    error: Some(message.clone()),
                });
                message
            })?;
        tracing::info!(port = %connection.name, baud, "UART 已连接");
        Ok(Worker {
            connection,
            stop,
            task: Some(task),
        })
    }
}

fn open_port(name: &str, baud: u32) -> Result<Box<dyn SerialPort>, String> {
    serialport::new(name, baud)
        .data_bits(serialport::DataBits::Eight)
        .parity(serialport::Parity::None)
        .stop_bits(serialport::StopBits::One)
        .flow_control(serialport::FlowControl::None)
        .timeout(READ_TIMEOUT)
        .open()
        .map_err(|error| format!("打开 {name} 失败：{error}"))
}

fn serial_worker(
    mut port: Box<dyn SerialPort>,
    mut writes: mpsc::Receiver<WriteRequest>,
    connection: &Arc<Connection>,
    stop: &AtomicBool,
    link: Weak<SerialLink>,
) {
    let mut data = [0; 4096];
    let error = loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(request) = writes.try_recv() {
            if !request.reply.is_closed() {
                let result = write_request(&mut *port, &request);
                let _ = request.reply.send(result);
            }
        }
        match port.read(&mut data) {
            Ok(0) => break "UART 设备已断开".to_string(),
            Ok(len) => connection.receive(&data[..len]),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                        | io::ErrorKind::WouldBlock
                ) => {}
            Err(error) => break format!("UART 读取失败：{error}"),
        }
    };
    // Drop the descriptor before publishing the disconnect, so the same port can be reopened.
    drop(port);
    if let Some(link) = link.upgrade() {
        link.state.send_if_modified(|state| {
            if !state
                .connection
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, connection))
            {
                return false;
            }
            tracing::warn!(port = %connection.name, %error);
            *state = ConnectionState {
                connection: None,
                error: Some(error),
            };
            true
        });
    }
}

fn write_request(port: &mut dyn SerialPort, request: &WriteRequest) -> Result<usize, String> {
    port.set_timeout(WRITE_TIMEOUT)
        .map_err(|error| error.to_string())?;
    let result =
        port.write_all(&request.bytes).and_then(
            |()| {
                if request.flush {
                    port.flush()
                } else {
                    Ok(())
                }
            },
        );
    port.set_timeout(READ_TIMEOUT)
        .map_err(|error| error.to_string())?;
    result
        .map(|()| request.bytes.len())
        .map_err(|error| format!("UART 发送失败：{error}"))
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
    let connection = state.serial.connection();
    LinkStatus {
        connected: connection.is_some(),
        port: connection
            .as_ref()
            .map(|connection| connection.name.clone()),
        baud: connection.as_ref().map(|connection| connection.baud),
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
    let target = if let Some(name) = request.port {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Err((StatusCode::UNPROCESSABLE_ENTITY, "串口路径不能为空".into()));
        }
        let baud = request.baud.unwrap_or(DEFAULT_BAUD);
        if baud == 0 {
            return Err((StatusCode::UNPROCESSABLE_ENTITY, "波特率必须大于 0".into()));
        }
        Some((name, baud))
    } else {
        None
    };
    let link = state.serial.clone();
    tokio::task::spawn_blocking(move || link.configure(target))
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("串口任务失败：{error}"),
            )
        })?
        .map_err(|message| (StatusCode::UNPROCESSABLE_ENTITY, message))?;
    Ok(Json(snapshot(&state).await))
}

pub async fn terminal(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    if !state.args.listen.ip().is_loopback() || !same_origin(&headers) {
        return Err((StatusCode::FORBIDDEN, "请从本机工作台打开 UART 终端".into()));
    }
    let changes = state.serial.state.subscribe();
    Ok(ws
        .max_frame_size(TERMINAL_INPUT)
        .max_message_size(TERMINAL_INPUT)
        .on_upgrade(move |socket| terminal_socket(socket, changes)))
}

fn same_origin(headers: &HeaderMap) -> bool {
    let Some((origin, host)) = headers.get(header::ORIGIN).zip(headers.get(header::HOST)) else {
        return false;
    };
    let Ok(origin) = origin.to_str().unwrap_or_default().parse::<Uri>() else {
        return false;
    };
    matches!(origin.scheme_str(), Some("http" | "https"))
        && origin.authority().is_some_and(|authority| {
            let name = authority.host().trim_matches(['[', ']']);
            let local = name.eq_ignore_ascii_case("localhost")
                || name
                    .parse::<IpAddr>()
                    .is_ok_and(|address| address.is_loopback());
            local
                && authority
                    .as_str()
                    .as_bytes()
                    .eq_ignore_ascii_case(host.as_bytes())
        })
}

fn terminal_status(state: &ConnectionState, history_bytes: usize) -> Message {
    let connection = state.connection.as_deref();
    Message::Text(
        serde_json::json!({
            "type": "status", "connected": connection.is_some(),
            "port": connection.map(|connection| &connection.name),
            "baud": connection.map(|connection| connection.baud),
            "error": state.error,
            "historyBytes": history_bytes,
        })
        .to_string()
        .into(),
    )
}

async fn terminal_socket(socket: WebSocket, mut changes: watch::Receiver<ConnectionState>) {
    let (mut sink, mut stream) = socket.split();
    let state = changes.borrow_and_update().clone();
    let (history, mut output) = state
        .connection
        .as_deref()
        .map(Connection::subscribe)
        .unzip();
    let history_bytes = history.as_ref().map_or(0, Bytes::len);
    if sink
        .send(terminal_status(&state, history_bytes))
        .await
        .is_err()
    {
        return;
    }
    if let Some(history) = history.filter(|history| !history.is_empty()) {
        if sink.send(Message::Binary(history)).await.is_err() {
            return;
        }
    }
    loop {
        tokio::select! {
            biased;
            changed = changes.changed() => {
                if changed.is_ok() {
                    let error = changes.borrow().error.clone();
                    let _ = sink.send(terminal_status(&ConnectionState { connection: None, error }, 0)).await;
                }
                // Each socket can write to its original port only. Reconnect to attach to the new port.
                break;
            }
            message = stream.next() => match message {
                Some(Ok(Message::Binary(bytes))) if !bytes.is_empty() => {
                    if let Some(connection) = &state.connection {
                        if let Err(message) = connection.send(bytes, false).await {
                            let response = serde_json::json!({"type": "error", "message": message});
                            if sink.send(Message::Text(response.to_string().into())).await.is_err() { break; }
                        }
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                _ => {}
            },
            event = async {
                match output.as_mut() {
                    Some(output) => output.recv().await,
                    None => std::future::pending().await,
                }
            } => match event {
                Ok(bytes) => if sink.send(Message::Binary(bytes)).await.is_err() { break; },
                Err(_) => break, // The next socket will replay the bounded UART history.
            },
        }
    }
    let _ = sink.close().await;
}

/// 供快捷指令调用：把原始字节写进控制台串口。
pub async fn send(link: &Arc<SerialLink>, bytes: Vec<u8>) -> Result<usize, String> {
    let connection = link
        .connection()
        .ok_or_else(|| "UART 未连接，请先在「通信配置」选择串口".to_string())?;
    connection.send(bytes.into(), true).await
}

/// 启动时按 `--serial` 连接；失败不阻止服务启动。
pub async fn connect_at_startup(state: &AppState) -> Option<String> {
    let name = state.args.serial.as_ref()?.to_string_lossy().into_owned();
    let baud = state.args.baud;
    let link = state.serial.clone();
    match tokio::task::spawn_blocking(move || link.configure(Some((name, baud)))).await {
        Ok(Ok(())) => None,
        Ok(Err(message)) => Some(message),
        Err(error) => Some(format!("串口任务失败：{error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_requires_a_matching_loopback_origin() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "127.0.0.1:5173".parse().unwrap());
        headers.insert(header::ORIGIN, "http://127.0.0.1:5173".parse().unwrap());
        assert!(same_origin(&headers));
        headers.insert(header::ORIGIN, "http://127.0.0.1:8787".parse().unwrap());
        assert!(!same_origin(&headers));
        headers.insert(header::HOST, "example.invalid:5173".parse().unwrap());
        headers.insert(
            header::ORIGIN,
            "http://example.invalid:5173".parse().unwrap(),
        );
        assert!(!same_origin(&headers));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn terminal_and_shortcut_share_the_port_and_reconnect_without_old_input() {
        use std::io::{Read, Write};

        let (mut device, port) = serialport::TTYPort::pair().unwrap();
        device.set_timeout(Duration::from_secs(1)).unwrap();
        let name = port.name().unwrap();
        drop(port);
        let link = Arc::new(SerialLink::default());
        link.configure(Some((name.clone(), DEFAULT_BAUD))).unwrap();
        let old = link.connection().unwrap();
        let (_, mut output) = old.subscribe();
        let write = "\x1b[32m设备\x1b[0m> ".as_bytes();
        device.write_all(write).unwrap();
        let receive = tokio::time::timeout(Duration::from_secs(1), async {
            let mut received = Vec::new();
            while received.len() < write.len() {
                received.extend(output.recv().await.unwrap());
            }
            received
        })
        .await
        .unwrap();
        assert_eq!(receive, write);
        assert_eq!(old.subscribe().0, write);

        let keys = b"\x1b[A\t\x03\x7f\r";
        assert_eq!(
            old.send(Bytes::from_static(keys), false).await.unwrap(),
            keys.len()
        );
        let mut input = [0; 7];
        device.read_exact(&mut input).unwrap();
        assert_eq!(&input, keys);
        assert_eq!(send(&link, b"help\n".to_vec()).await.unwrap(), 5);
        let mut shortcut = [0; 5];
        device.read_exact(&mut shortcut).unwrap();
        assert_eq!(&shortcut, b"help\n");

        link.configure(Some((name, DEFAULT_BAUD))).unwrap();
        let current = link.connection().unwrap();
        assert!(!Arc::ptr_eq(&old, &current));
        assert!(current.subscribe().0.is_empty());
        assert!(old.send(Bytes::from_static(b"old"), false).await.is_err());
        let mut state = link.state.subscribe();
        drop(device);
        tokio::time::timeout(Duration::from_secs(1), state.changed())
            .await
            .unwrap()
            .unwrap();
        assert!(state.borrow().connection.is_none());
        assert!(state.borrow().error.is_some());
    }
}
