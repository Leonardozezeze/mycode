use std::{
    fs::{self, File},
    io::{self, BufReader},
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    body::Body,
    extract::{Path as RoutePath, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use station_protocol::archive::Samples;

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

#[derive(Deserialize)]
struct Metadata {
    project: String,
    columns: Vec<String>,
}

struct Session {
    info: SessionInfo,
    reader: Samples<BufReader<File>>,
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
        let sidecar = path.with_extension("json");
        let meta = sidecar
            .symlink_metadata()
            .ok()
            .filter(|entry| entry.is_file() && entry.len() <= 2 * 1024 * 1024)
            .and_then(|_| File::open(sidecar).ok())
            .and_then(|file| serde_json::from_reader::<_, Metadata>(BufReader::new(file)).ok())
            .filter(|meta| meta.columns.len() == channels)
            .unwrap_or_else(|| Metadata {
                project: id.clone(),
                columns: (1..=channels)
                    .map(|index| format!("channel_{index}"))
                    .collect(),
            });
        let info = SessionInfo {
            id,
            project: meta.project,
            columns: meta.columns,
            started_ms: header.started_ms,
            duration,
            samples,
            size: 0,
            active: false,
        };
        Ok(Self { info, reader })
    }

    fn seek_range(&mut self, from: f64) -> io::Result<u64> {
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
        self.reader.seek_sample(low)?;
        Ok(low)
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

fn directory(state: &AppState) -> Result<PathBuf, ApiError> {
    state
        .args
        .history_dir
        .clone()
        .or_else(|| state.args.record_dir.clone())
        .ok_or((
            StatusCode::NOT_FOUND,
            "启动服务时请指定 --record-dir 或 --history-dir".into(),
        ))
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
    let directory = directory(&state)?;
    let active = state.recording.lock().ok().and_then(|guard| guard.clone());
    on_disk(move || {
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
}

fn query_view(mut session: Session, from: f64, to: f64) -> io::Result<View> {
    let start = session.seek_range(from)?;
    let columns = session.info.columns.len();
    let bucket_count = (160_000 / (columns * (2 + 2 * columns))).clamp(1, 400);
    let width = ((to - from) / bucket_count as f64).max(f64::EPSILON);
    let mut rows = Vec::new();
    let mut bucket = None::<(usize, Bucket)>;
    let mut source_rows = 0;
    for index in start..session.info.samples {
        let Some((time, values)) = session.reader.next_sample()? else {
            break;
        };
        if time > to {
            break;
        }
        source_rows += 1;
        let position = (((time - from) / width) as usize).min(bucket_count - 1);
        let row = Arc::new(Row {
            index,
            time,
            values,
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
    Ok(View { rows, source_rows })
}

pub async fn view(
    State(state): State<AppState>,
    RoutePath(id): RoutePath<String>,
    Query(range): Query<Range>,
) -> Result<impl IntoResponse, ApiError> {
    let directory = directory(&state)?;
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
    let directory = directory(&state)?;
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
            let result = session.reader.next_sample();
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
    let directory = directory(&state)?;
    let active = state.recording.lock().ok().and_then(|guard| guard.clone());
    on_disk(move || {
        let mut deleted = 0;
        let mut failed = Vec::new();
        let mut skipped = None;
        for entry in fs::read_dir(&directory).map_err(io_error)? {
            let Ok(entry) = entry else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.to_ascii_lowercase().ends_with(".swave") {
                continue;
            }
            let path = directory.join(&name);
            if active.as_deref() == Some(path.as_path()) {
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
    let directory = directory(&state)?;
    let active = state.recording.lock().ok().and_then(|guard| guard.clone());
    on_disk(move || {
        let path = session_path(&directory, &id)?;
        if active.as_deref() == Some(path.as_path()) {
            return Err((StatusCode::CONFLICT, "该会话正在录制，不能删除".into()));
        }
        fs::remove_file(&path).map_err(io_error)?;
        let _ = fs::remove_file(path.with_extension("json"));
        tracing::info!(session = %id, "删除历史会话");
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

fn zip_session(path: &Path) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    use std::io::Write as _;

    let sidecar = path.with_extension("json");
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buffer);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for file in [path.to_path_buf(), sidecar] {
            if !file.is_file() {
                continue;
            }
            let name = file
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "session.bin".into());
            zip.start_file(name, options)?;
            zip.write_all(&fs::read(&file)?)?;
        }
        zip.finish()?;
    }
    Ok(buffer.into_inner())
}

/// 导出会话：`.swave` 和同名 JSON 打包成 zip，浏览器按附件下载。
pub async fn export(
    State(state): State<AppState>,
    RoutePath(id): RoutePath<String>,
) -> Result<Response, ApiError> {
    let directory = directory(&state)?;
    let name = id.clone();
    let bytes = on_disk(move || {
        let path = session_path(&directory, &name)?;
        zip_session(&path).map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("打包会话失败：{error}"),
            )
        })
    })
    .await?;
    let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{id}.zip\""))
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "无效的会话文件名".into()))?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/zip"),
            ),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        bytes,
    )
        .into_response())
}
