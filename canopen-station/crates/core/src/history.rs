use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Seek},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

use axum::{
    body::{Body, Bytes},
    extract::{Path as RoutePath, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use station_protocol::archive::{Metadata, Replay, Samples, INVALID, UNCHANGED};
use tokio::io::AsyncReadExt;

use crate::AppState;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionInfo {
    id: String,
    project: String,
    columns: Vec<String>,
    started_ms: i64,
    duration: f64,
    samples: u64,
    /// .swave + 同名 JSON 的字节数。
    size: u64,
    /// 是否正在录制（清理时要跳过）。
    active: bool,
}

struct Session {
    info: SessionInfo,
    reader: Samples<BufReader<File>>,
    replay: Replay,
    marked_updates: bool,
}

impl Session {
    fn open(directory: &Path, id: String) -> io::Result<Self> {
        if !id.to_ascii_lowercase().ends_with(".swave")
            || Path::new(&id).file_name().and_then(|name| name.to_str()) != Some(id.as_str())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "无效的会话名称",
            ));
        }
        let path = directory.join(&id);
        if !path.symlink_metadata()?.is_file() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "会话不存在"));
        }
        let file = File::open(&path)?;
        let length = file.metadata()?.len();
        let mut reader = Samples::open(BufReader::new(file))?;
        let header = reader.header;
        let channels = header.channels as usize;
        let samples = (length - 24) / ((channels as u64 + 1) * 8);
        let duration = if samples > 0 {
            reader.seek_sample(samples - 1)?;
            reader.next_sample()?.map_or(0.0, |(time, _)| time)
        } else {
            0.0
        };
        let meta = Metadata::read(&path)
            .ok()
            .flatten()
            .filter(|meta| meta.columns.len() == channels)
            .unwrap_or_else(|| Metadata::unnamed(id.clone(), channels));
        let project = meta.project.clone();
        // Early v3 archives used the same NaN for an absent update and an invalid sample.
        let marked_updates = meta.stale_ms.is_some() || meta.replay.is_some() || channels == 1;
        let replay = Replay::new(meta, channels)?;
        let info = SessionInfo {
            id,
            project,
            columns: replay.columns.clone(),
            started_ms: header.started_ms,
            duration,
            samples,
            size: 0,
            active: false,
        };
        Ok(Self {
            info,
            reader,
            replay,
            marked_updates,
        })
    }

    fn seek_range(&mut self, from: f64) -> io::Result<u64> {
        let start = self.find_sample(from)?;
        self.replay.reset();
        let lookback = self.replay.lookback_secs();
        let first = if lookback > 0.0 && from > 0.0 {
            self.find_sample((from - lookback).max(0.0))?
        } else {
            start
        };
        self.reader.seek_sample(first)?;
        for _ in first..start {
            self.next_sample()?;
        }
        Ok(start)
    }

    fn find_sample(&mut self, from: f64) -> io::Result<u64> {
        let mut low = 0;
        let mut high = self.info.samples;
        while low < high {
            let mid = low + (high - low) / 2;
            self.reader.seek_sample(mid)?;
            let before = self
                .reader
                .next_sample()?
                .is_some_and(|(time, _)| time < from);
            if before {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        Ok(low)
    }

    fn next_sample(&mut self) -> io::Result<Option<(f64, Vec<f64>)>> {
        self.reader
            .next_sample()?
            .map(|(time, values)| {
                self.replay
                    .expand(time, values)
                    .map(|values| (time, values))
            })
            .transpose()
    }
}

#[derive(Deserialize)]
pub struct Range {
    from: Option<f64>,
    to: Option<f64>,
}

impl Range {
    fn bounds(&self, duration: f64) -> Result<(f64, f64), ApiError> {
        let from = self.from.unwrap_or(0.0);
        let to = self.to.unwrap_or(duration);
        if !from.is_finite() || !to.is_finite() || from < 0.0 || to < from {
            return Err((StatusCode::BAD_REQUEST, "时间区间无效".into()));
        }
        Ok((from, to))
    }
}

type ApiError = (StatusCode, String);

fn io_error(error: io::Error) -> ApiError {
    let code = match error.kind() {
        io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
        io::ErrorKind::InvalidInput => StatusCode::BAD_REQUEST,
        io::ErrorKind::InvalidData => StatusCode::UNPROCESSABLE_ENTITY,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    tracing::debug!(%error, "读取归档失败");
    (code, "无法读取会话文件".into())
}

async fn on_disk<T: Send + 'static>(
    run: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(run).await.map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "归档读取任务异常退出".into(),
        )
    })?
}

pub async fn list(State(state): State<AppState>) -> Result<impl IntoResponse, ApiError> {
    let directory = state.history_dir.clone();
    let default_history = state.args.history_dir.is_none();
    let recording = state.recording.clone();
    on_disk(move || {
        let directory = match fs::canonicalize(directory) {
            Ok(directory) => directory,
            Err(error) if default_history && error.kind() == io::ErrorKind::NotFound => {
                return Ok(Json(Vec::new()));
            }
            Err(error) => return Err(io_error(error)),
        };
        let active = recording
            .lock()
            .ok()
            .and_then(|guard| guard.active_path().map(Path::to_owned));
        let mut sessions: Vec<_> = fs::read_dir(&directory)
            .map_err(io_error)?
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter_map(|name| {
                let session = Session::open(&directory, name.clone()).ok()?;
                let path = directory.join(&name);
                let mut info = session.info;
                info.size = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0)
                    + fs::metadata(path.with_extension("json"))
                        .map(|meta| meta.len())
                        .unwrap_or(0);
                info.active = active.as_deref() == Some(path.as_path());
                Some(info)
            })
            .collect();
        sessions.sort_unstable_by(|a, b| {
            b.started_ms
                .cmp(&a.started_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(Json(sessions))
    })
    .await
}

#[derive(Serialize)]
struct Row {
    #[serde(skip)]
    index: u64,
    time: f64,
    values: Vec<f64>,
    #[serde(skip)]
    segments: Vec<u64>,
}

struct Bucket {
    first: Arc<Row>,
    last: Arc<Row>,
    minima: Vec<Option<Arc<Row>>>,
    maxima: Vec<Option<Arc<Row>>>,
}

impl Bucket {
    fn new(row: Arc<Row>) -> Self {
        let count = row.values.len();
        let mut bucket = Self {
            first: row.clone(),
            last: row.clone(),
            minima: vec![None; count],
            maxima: vec![None; count],
        };
        bucket.push(row);
        bucket
    }

    fn push(&mut self, row: Arc<Row>) {
        for (column, value) in row
            .values
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, value)| value.is_finite())
        {
            let min = &mut self.minima[column];
            if min
                .as_ref()
                .is_none_or(|current| value < current.values[column])
            {
                *min = Some(row.clone());
            }
            let max = &mut self.maxima[column];
            if max
                .as_ref()
                .is_none_or(|current| value > current.values[column])
            {
                *max = Some(row.clone());
            }
        }
        self.last = row;
    }

    fn finish(self, rows: &mut Vec<Arc<Row>>) {
        let mut selected: Vec<_> = self
            .minima
            .into_iter()
            .chain(self.maxima)
            .flatten()
            .chain([self.first, self.last])
            .collect();
        selected.sort_unstable_by_key(|row| row.index);
        selected.dedup_by_key(|row| row.index);
        rows.extend(selected);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct View {
    rows: Vec<Arc<Row>>,
    source_rows: u64,
    gaps: Vec<Vec<[f64; 2]>>,
}

#[derive(Clone, Copy, Default)]
struct Continuity {
    segment: u64,
    expiry: Option<f64>,
}

fn retained_gaps(rows: &[Arc<Row>], columns: usize) -> Vec<Vec<[f64; 2]>> {
    let mut last = vec![None; columns];
    let mut gaps = vec![Vec::new(); columns];
    for row in rows {
        for (column, _) in row
            .values
            .iter()
            .enumerate()
            .filter(|(_, value)| value.is_finite())
        {
            let segment = row.segments[column];
            if let Some((previous, from)) = last[column].replace((segment, row.time)) {
                if previous != segment && from < row.time {
                    // Even if decimation dropped the invalid row, these samples must not be joined.
                    gaps[column].push([from, row.time]);
                }
            }
        }
    }
    gaps
}

fn query_view(mut session: Session, from: f64, to: f64) -> io::Result<View> {
    let start = session.seek_range(from)?;
    let columns = session.info.columns.len();
    let bucket_count = (160_000 / (columns * (2 + 2 * columns))).clamp(1, 400);
    let width = ((to - from) / bucket_count as f64).max(f64::EPSILON);
    let mut rows = Vec::new();
    let mut bucket = None::<(usize, Bucket)>;
    let mut source_rows = 0;
    let mut continuity = vec![Continuity::default(); columns];
    for index in start..session.info.samples {
        let Some((time, values)) = session.next_sample()? else {
            break;
        };
        if time > to {
            break;
        }
        source_rows += 1;
        for (column, (&value, current)) in values.iter().zip(&mut continuity).enumerate() {
            if value.is_finite() {
                if current.segment == 0 || current.expiry.is_some_and(|expiry| time >= expiry) {
                    current.segment = index + 1;
                }
                current.expiry = session.replay.expiry(column, time);
            } else if value.to_bits() == INVALID.to_bits()
                || session.marked_updates && value.to_bits() != UNCHANGED.to_bits()
            {
                *current = Continuity::default();
            }
        }
        let position = (((time - from) / width) as usize).min(bucket_count - 1);
        let row = Arc::new(Row {
            index,
            time,
            values,
            segments: continuity.iter().map(|current| current.segment).collect(),
        });
        if let Some((current, bucket)) = &mut bucket {
            if *current == position {
                bucket.push(row);
                continue;
            }
        }
        if let Some((_, previous)) = bucket.replace((position, Bucket::new(row))) {
            previous.finish(&mut rows);
        }
    }
    if let Some((_, bucket)) = bucket {
        bucket.finish(&mut rows);
    }
    let gaps = retained_gaps(&rows, columns);
    Ok(View {
        rows,
        source_rows,
        gaps,
    })
}

pub async fn view(
    State(state): State<AppState>,
    RoutePath(id): RoutePath<String>,
    Query(range): Query<Range>,
) -> Result<impl IntoResponse, ApiError> {
    let directory = state.history_dir.clone();
    on_disk(move || {
        let session = Session::open(&directory, id).map_err(io_error)?;
        let (from, to) = range.bounds(session.info.duration)?;
        Ok(Json(query_view(session, from, to).map_err(io_error)?))
    })
    .await
}

pub async fn csv(
    State(state): State<AppState>,
    RoutePath(id): RoutePath<String>,
    Query(range): Query<Range>,
) -> Result<Response, ApiError> {
    let directory = state.history_dir.clone();
    let (mut session, start, to) = on_disk(move || {
        let mut session = Session::open(&directory, id).map_err(io_error)?;
        let (from, to) = range.bounds(session.info.duration)?;
        let start = session.seek_range(from).map_err(io_error)?;
        Ok((session, start, to))
    })
    .await?;

    let (tx, rx) = tokio::sync::mpsc::channel(4);
    tokio::task::spawn_blocking(move || {
        use std::fmt::Write;
        let mut chunk = String::from("time_s");
        for column in &session.info.columns {
            let _ = write!(chunk, ",\"{}\"", column.replace('"', "\"\""));
        }
        chunk.push('\n');
        for _ in start..session.info.samples {
            let result = session.next_sample();
            let (time, values) = match result {
                Ok(Some(row)) if row.0 <= to => row,
                Ok(_) => break,
                Err(error) => {
                    let _ = tx.blocking_send(Err(error));
                    return;
                }
            };
            let _ = write!(chunk, "{time}");
            for value in values {
                chunk.push(',');
                if value.is_finite() {
                    let _ = write!(chunk, "{value}");
                }
            }
            chunk.push('\n');
            if chunk.len() >= 32768 && tx.blocking_send(Ok(std::mem::take(&mut chunk))).is_err() {
                return;
            }
        }
        if !chunk.is_empty() {
            let _ = tx.blocking_send(Ok(chunk));
        }
    });

    let stream = futures_util::stream::unfold(rx, |mut rx| async {
        rx.recv().await.map(|part| (part, rx))
    });
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=session.csv",
            ),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

fn session_path(directory: &Path, id: &str) -> Result<PathBuf, ApiError> {
    if !id.to_ascii_lowercase().ends_with(".swave")
        || Path::new(id).file_name().and_then(|name| name.to_str()) != Some(id)
    {
        return Err((StatusCode::BAD_REQUEST, "无效的会话名称".into()));
    }
    let path = directory.join(id);
    if !path
        .symlink_metadata()
        .map(|meta| meta.is_file())
        .unwrap_or(false)
    {
        return Err((StatusCode::NOT_FOUND, "会话不存在".into()));
    }
    Ok(path)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cleanup {
    deleted: usize,
    failed: Vec<String>,
    /// 正在录制、因此被跳过的会话。
    skipped: Option<String>,
}

fn require_local(state: &AppState, action: &str) -> Result<(), ApiError> {
    if state.args.listen.ip().is_loopback() {
        Ok(())
    } else {
        Err((StatusCode::FORBIDDEN, format!("请通过本机监听地址{action}")))
    }
}

/// 一键清理：删除目录里所有已完成的会话，保留正在写入的那个。
pub async fn cleanup(State(state): State<AppState>) -> Result<Json<Cleanup>, ApiError> {
    require_local(&state, "清理历史会话")?;
    let directory = state.history_dir.clone();
    let recording = state.recording.clone();
    on_disk(move || {
        let directory = fs::canonicalize(directory).map_err(io_error)?;
        let mut deleted = 0;
        let mut failed = Vec::new();
        let mut skipped = None;
        for entry in fs::read_dir(&directory).map_err(io_error)? {
            let Ok(entry) = entry else { continue };
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !name.to_ascii_lowercase().ends_with(".swave") {
                continue;
            }
            let path = directory.join(&name);
            let active = recording.lock().map_err(|_| recording_state_error())?;
            if active.active_path() == Some(path.as_path()) {
                skipped = Some(name);
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => {
                    let _ = fs::remove_file(path.with_extension("json"));
                    deleted += 1;
                }
                Err(error) => failed.push(format!("{name}: {error}")),
            }
        }
        tracing::info!(deleted, failed = failed.len(), "清理历史会话");
        Ok(Json(Cleanup {
            deleted,
            failed,
            skipped,
        }))
    })
    .await
}

/// 删除单个会话（.swave + 同名 JSON）。
pub async fn remove(
    State(state): State<AppState>,
    RoutePath(id): RoutePath<String>,
) -> Result<StatusCode, ApiError> {
    require_local(&state, "删除会话")?;
    let directory = state.history_dir.clone();
    let recording = state.recording.clone();
    on_disk(move || {
        let directory = fs::canonicalize(directory).map_err(io_error)?;
        let active = recording.lock().map_err(|_| recording_state_error())?;
        let path = session_path(&directory, &id)?;
        if active.active_path() == Some(path.as_path()) {
            return Err((StatusCode::CONFLICT, "该会话正在录制，不能删除".into()));
        }
        fs::remove_file(&path).map_err(io_error)?;
        let _ = fs::remove_file(path.with_extension("json"));
        tracing::info!(session = %id, "删除历史会话");
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

fn recording_state_error() -> ApiError {
    (StatusCode::INTERNAL_SERVER_ERROR, "录制状态不可用".into())
}

fn open_export_file(directory: &Path) -> io::Result<File> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    loop {
        let serial = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(
            ".station-export-{}-{serial}.tmp",
            std::process::id()
        ));
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => {
                // The open descriptor remains readable, and closing it releases the temporary ZIP.
                fs::remove_file(path)?;
                return Ok(file);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

fn zip_session(output: File, sources: Vec<(String, File, u64)>) -> io::Result<File> {
    let mut zip = zip::ZipWriter::new(output);
    for (name, file, size) in sources {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            // Leave room for deflate overhead near the ZIP32 threshold.
            .large_file(size >= u64::from(u32::MAX) - 16 * 1024 * 1024);
        zip.start_file(name, options)?;
        if io::copy(&mut file.take(size), &mut zip)? != size {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "会话文件在导出过程中被截短",
            ));
        }
    }
    let mut file = zip.finish()?;
    file.rewind()?;
    Ok(file)
}

/// 导出会话：`.swave` 和同名 JSON 打包成 zip，浏览器按附件下载。
pub async fn export(
    State(state): State<AppState>,
    RoutePath(id): RoutePath<String>,
) -> Result<Response, ApiError> {
    let directory = state.history_dir.clone();
    let recording = state.recording.clone();
    let name = id.clone();
    let (file, length) = on_disk(move || {
        let sources = {
            // Open both files before a simultaneous history cleanup can unlink either one.
            let _recording = recording.lock().map_err(|_| recording_state_error())?;
            let path = session_path(&directory, &name)?;
            let samples = File::open(&path).map_err(io_error)?;
            let size = samples.metadata().map_err(io_error)?.len();
            let mut sources = vec![(name, samples, size)];
            let sidecar = path.with_extension("json");
            match sidecar.symlink_metadata() {
                Ok(meta) if meta.is_file() => {
                    let metadata = File::open(&sidecar).map_err(io_error)?;
                    sources.push((
                        sidecar.file_name().unwrap().to_string_lossy().into_owned(),
                        metadata,
                        meta.len(),
                    ));
                }
                Ok(_) => {
                    return Err(io_error(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "无效的会话元数据文件",
                    )))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_error(error)),
            }
            sources
        };
        let build = || -> io::Result<(File, u64)> {
            let output = open_export_file(&directory).or_else(|error| {
                if matches!(
                    error.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
                ) {
                    open_export_file(&std::env::temp_dir())
                } else {
                    Err(error)
                }
            })?;
            let file = zip_session(output, sources)?;
            let length = file.metadata()?.len();
            Ok((file, length))
        };
        build().map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("打包会话失败：{error}"),
            )
        })
    })
    .await?;
    let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{id}.zip\""))
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "无效的会话文件名".into()))?;
    let stream =
        futures_util::stream::try_unfold(tokio::fs::File::from_std(file), |mut file| async move {
            let mut buffer = vec![0; 64 * 1024];
            let read = file.read(&mut buffer).await?;
            buffer.truncate(read);
            Ok::<_, io::Error>((read != 0).then(|| (Bytes::from(buffer), file)))
        });
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/zip"),
            ),
            (header::CONTENT_DISPOSITION, disposition),
            (header::CONTENT_LENGTH, HeaderValue::from(length)),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}
