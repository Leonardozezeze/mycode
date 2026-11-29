use std::{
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
use station_protocol::archive::{self, Header};
use tracing::{error, info, warn};

#[derive(Serialize)]
pub struct Layout {
    pub project: String,
    pub columns: Vec<String>,
    #[serde(skip)]
    pub slots: Vec<usize>,
}

pub struct Sample {
    pub layout: Arc<Layout>,
    pub values: Vec<f64>,
    pub received: Instant,
    pub received_ms: u64,
}

pub struct Recorder {
    tx: Option<SyncSender<Sample>>,
    writer: Option<JoinHandle<io::Result<()>>>,
}

impl Recorder {
    /// `active` 与网页共享：写入线程把当前会话路径放进去，
    /// 清理历史会话时据此跳过正在录制的文件。
    pub fn start(directory: PathBuf, active: Arc<Mutex<Option<PathBuf>>>) -> io::Result<Self> {
        fs::create_dir_all(&directory)?;
        let (tx, rx) = mpsc::sync_channel(4096);
        let writer = thread::Builder::new()
            .name("station-archive".into())
            .spawn(move || {
                let result = write_sessions(&directory, rx, active);
                if let Err(error) = &result {
                    error!(%error, "归档写入停止");
                }
                result
            })?;
        Ok(Self {
            tx: Some(tx),
            writer: Some(writer),
        })
    }

    pub fn enqueue(&mut self, sample: Sample) {
        let Some(tx) = &self.tx else { return };
        match tx.try_send(sample) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                warn!("归档写入队列已满，结束本次录制并保留已排队的采样");
                self.tx = None;
            }
            Err(TrySendError::Disconnected(_)) => self.tx = None,
        }
    }

    pub fn finish(&mut self) {
        self.tx.take();
        if let Some(writer) = self.writer.take() {
            if writer.join().is_err() {
                error!("归档线程异常退出");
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
    fn open(
        directory: &Path,
        sample: &Sample,
        active: &Arc<Mutex<Option<PathBuf>>>,
    ) -> io::Result<Self> {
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
        let result = (|| {
            let mut meta = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&sidecar)?;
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
        } else {
            if let Ok(mut guard) = active.lock() {
                *guard = Some(path.clone());
            }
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
    active: Arc<Mutex<Option<PathBuf>>>,
) -> io::Result<()> {
    // 线程退出或出错时清掉“正在录制”，避免历史清理永远跳过旧文件。
    struct ClearActive(Arc<Mutex<Option<PathBuf>>>);
    impl Drop for ClearActive {
        fn drop(&mut self) {
            if let Ok(mut guard) = self.0.lock() {
                *guard = None;
            }
        }
    }
    let _clear = ClearActive(active.clone());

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
                    session = Some(Session::open(directory, &sample, &active)?);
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
