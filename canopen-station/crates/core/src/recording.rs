use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use serde::Serialize;
use station_protocol::{
    archive::{self, DerivedColumn, Header, Metadata, ReplayMetadata},
    ProjectConfig, SignalSource,
};
use tracing::{error, info, warn};

#[derive(Serialize)]
pub struct Layout {
    #[serde(flatten)]
    pub metadata: Metadata,
    #[serde(skip)]
    pub slots: Vec<usize>,
}

impl Layout {
    pub fn for_project(config: &ProjectConfig, stale_ms: u64) -> Option<Self> {
        let stored_inputs: HashSet<_> = config
            .signals
            .iter()
            .filter(|signal| signal.recorded && signal.source == SignalSource::CanopenTpdo)
            .map(|signal| signal.id.as_str())
            .collect();
        let recorded = config
            .signals
            .iter()
            .enumerate()
            .filter(|(_, signal)| signal.recorded);
        let mut positions = HashMap::new();
        let mut slots = Vec::new();
        let mut columns = Vec::new();
        let mut formulas = Vec::new();
        let mut has_live_signal = false;
        for (position, ((slot, signal), key)) in recorded.zip(config.archive_keys()).enumerate() {
            has_live_signal |= matches!(
                signal.source,
                SignalSource::CanopenTpdo | SignalSource::Derived
            );
            if let Some(derived) = &signal.derived {
                let inputs = [&derived.left, &derived.right]
                    .into_iter()
                    .filter_map(|operand| operand.signal_id());
                if inputs.into_iter().all(|id| stored_inputs.contains(id)) {
                    formulas.push((position, key, signal, derived));
                    continue;
                }
            }
            positions.insert(signal.id.as_str(), columns.len());
            columns.push(key);
            slots.push(slot);
        }
        let derived: Vec<_> = formulas
            .into_iter()
            .map(|(position, key, signal, derived)| DerivedColumn {
                position,
                key,
                calculation: crate::project::compile_calculation(signal, derived, |id| {
                    positions.get(id).copied()
                })
                .expect("公式输入已纳入录制"),
            })
            .collect();
        has_live_signal.then(|| Self {
            metadata: Metadata {
                project: config.name.clone(),
                columns,
                stale_ms: Some(stale_ms),
                replay: (!derived.is_empty()).then_some(ReplayMetadata { stale_ms, derived }),
            },
            slots,
        })
    }
}

pub struct Sample {
    pub layout: Arc<Layout>,
    pub values: Vec<f64>,
    pub received: Instant,
    pub received_ms: u64,
}

#[derive(Default)]
pub struct RecorderState {
    active: Option<(PathBuf, Arc<Layout>)>,
    pub error: Option<String>,
}

impl RecorderState {
    pub fn active_path(&self) -> Option<&Path> {
        self.active.as_ref().map(|(path, _)| path.as_path())
    }

    pub fn recording_layout(&self, layout: &Arc<Layout>) -> bool {
        self.active
            .as_ref()
            .is_some_and(|(_, current)| Arc::ptr_eq(current, layout))
    }
}

pub struct Recorder {
    tx: Option<SyncSender<Sample>>,
    writer: Option<JoinHandle<io::Result<()>>>,
    state: Arc<Mutex<RecorderState>>,
}

impl Recorder {
    pub fn start_for_connection(
        directory: &Path,
        state: Arc<Mutex<RecorderState>>,
    ) -> Option<Self> {
        match Self::start(directory.to_path_buf(), state.clone()) {
            Ok(recorder) => Some(recorder),
            Err(error) => {
                error!(%error, directory = %directory.display(), "无法启动录制，继续 CAN 采集");
                if let Ok(mut state) = state.lock() {
                    state.error = Some(format!("无法启动录制：{error}"));
                }
                None
            }
        }
    }

    /// 录制状态与网页共享：写入线程把当前会话路径放进去，
    /// 清理历史会话时据此跳过正在录制的文件。
    pub fn start(directory: PathBuf, state: Arc<Mutex<RecorderState>>) -> io::Result<Self> {
        fs::create_dir_all(&directory)?;
        let directory = fs::canonicalize(directory)?;
        let (tx, rx) = mpsc::sync_channel(4096);
        let writer_state = state.clone();
        let writer = thread::Builder::new()
            .name("station-archive".into())
            .spawn(move || {
                let result = write_sessions(&directory, rx, writer_state.clone());
                if let Err(error) = &result {
                    error!(%error, "归档写入停止");
                    if let Ok(mut state) = writer_state.lock() {
                        state.error = Some(format!("归档写入失败：{error}"));
                    }
                }
                result
            })?;
        Ok(Self {
            tx: Some(tx),
            writer: Some(writer),
            state,
        })
    }

    pub fn enqueue(&mut self, sample: Sample) {
        let Some(tx) = &self.tx else { return };
        match tx.try_send(sample) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                warn!("归档写入队列已满，结束本次录制并保留已排队的采样");
                if let Ok(mut state) = self.state.lock() {
                    state.error = Some("归档写入队列已满".into());
                }
                self.tx = None;
            }
            Err(TrySendError::Disconnected(_)) => {
                if let Ok(mut state) = self.state.lock() {
                    state.error.get_or_insert_with(|| "归档线程已退出".into());
                }
                self.tx = None;
            }
        }
    }

    pub fn finish(&mut self) {
        self.tx.take();
        if let Some(writer) = self.writer.take() {
            if writer.join().is_err() {
                error!("归档线程异常退出");
                if let Ok(mut state) = self.state.lock() {
                    state.error = Some("归档线程异常退出".into());
                }
            }
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.finish();
    }
}

struct Session {
    layout: Arc<Layout>,
    started: Instant,
    output: BufWriter<File>,
    last_flush: Instant,
}

impl Session {
    fn open(directory: &Path, sample: &Sample, state: &Mutex<RecorderState>) -> io::Result<Self> {
        // 历史删除也持有此锁，避免在文件出现后、会话注册前删掉它。
        let mut state = state
            .lock()
            .map_err(|_| io::Error::other("录制状态不可用"))?;
        let mut suffix = 0;
        let (path, file) = loop {
            let path = directory.join(format!("session-{}-{suffix}.swave", sample.received_ms));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => break (path, file),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => suffix += 1,
                Err(error) => return Err(error),
            }
        };
        let sidecar = path.with_extension("json");
        let mut created_sidecar = false;
        let result = (|| {
            let mut meta = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&sidecar)?;
            created_sidecar = true;
            serde_json::to_writer_pretty(&mut meta, &*sample.layout)?;
            meta.sync_all()?;
            let mut output = BufWriter::new(file);
            Header::write_v3(&mut output, sample.values.len(), sample.received_ms as i64)?;
            output.flush()?;
            Ok(Self {
                layout: sample.layout.clone(),
                started: sample.received,
                output,
                last_flush: Instant::now(),
            })
        })();
        if result.is_err() {
            let _ = fs::remove_file(&path);
            if created_sidecar {
                let _ = fs::remove_file(sidecar);
            }
        } else {
            state.active = Some((path.clone(), sample.layout.clone()));
            info!(path = %path.display(), "开始归档会话");
        }
        result
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()?;
        self.output.get_ref().sync_data()?;
        self.last_flush = Instant::now();
        Ok(())
    }
}

fn write_sessions(
    directory: &Path,
    rx: Receiver<Sample>,
    state: Arc<Mutex<RecorderState>>,
) -> io::Result<()> {
    // 线程退出或出错时清掉“正在录制”，避免历史清理永远跳过旧文件。
    struct ClearActive(Arc<Mutex<RecorderState>>);
    impl Drop for ClearActive {
        fn drop(&mut self) {
            if let Ok(mut guard) = self.0.lock() {
                guard.active = None;
                if thread::panicking() {
                    guard.error = Some("归档线程异常退出".into());
                }
            }
        }
    }
    let _clear = ClearActive(state.clone());

    let mut session: Option<Session> = None;
    let flush_interval = Duration::from_secs(1);
    loop {
        match rx.recv_timeout(flush_interval) {
            Ok(sample) => {
                if session
                    .as_ref()
                    .is_none_or(|current| !Arc::ptr_eq(&current.layout, &sample.layout))
                {
                    if let Some(current) = &mut session {
                        current.flush()?;
                    }
                    session = Some(Session::open(directory, &sample, &state)?);
                }
                let current = session.as_mut().unwrap();
                archive::write_sample(
                    &mut current.output,
                    sample
                        .received
                        .duration_since(current.started)
                        .as_secs_f64(),
                    &sample.values,
                )?;
                if current.last_flush.elapsed() >= flush_interval {
                    current.flush()?;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if let Some(current) = &mut session {
                    current.flush()?;
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(current) = &mut session {
                    current.flush()?;
                }
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_queue_reports_failure_and_retains_queued_samples() {
        let (tx, rx) = mpsc::sync_channel(1);
        let state = Arc::new(Mutex::new(RecorderState::default()));
        let mut recorder = Recorder {
            tx: Some(tx),
            writer: None,
            state: state.clone(),
        };
        let layout = Arc::new(Layout {
            metadata: Metadata {
                project: "test".into(),
                columns: vec!["lane".into()],
                stale_ms: None,
                replay: None,
            },
            slots: vec![0],
        });
        let sample = |value| Sample {
            layout: layout.clone(),
            values: vec![value],
            received: Instant::now(),
            received_ms: 123,
        };
        recorder.enqueue(sample(1.0));
        recorder.enqueue(sample(2.0));
        assert_eq!(
            state.lock().unwrap().error.as_deref(),
            Some("归档写入队列已满")
        );
        assert_eq!(rx.try_recv().unwrap().values, vec![1.0]);
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }
}
