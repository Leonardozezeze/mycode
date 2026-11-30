//! 设备库：设备型号 + EDS 引用 + 物理节点绑定。
//!
//! 分工：
//! - `eds/` 存厂商原始 EDS，模板不复制内容；
//! - `devices.json` 存设备型号（身份码、名称、EDS 文件名）；
//! - `bindings` 记录 `接口:节点 → 设备`，模板的 `devices` 段会同步到这里；
//! - 对象字典由后端解析后按节点提供给前端。

use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, File, OpenOptions},
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::Duration,
};

use axum::{
    body::Bytes,
    extract::{Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use station_protocol::DeviceRef;

use crate::{diagnostics, eds, AppState};

type ApiError = (StatusCode, String);

/// 设备库导出/导入压缩包的上限。
const MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_code: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_type: Option<u32>,
    /// `eds/` 下的文件名；为空表示还没有对象字典。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eds: Option<String>,
    #[serde(default)]
    pub note: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub interface: String,
    pub node: u8,
    pub device: String,
    #[serde(default)]
    pub note: String,
    /// 设备读不到身份码时，由人工确认“这个节点就是这台设备”。
    #[serde(default)]
    pub confirmed: bool,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct LibraryFile {
    #[serde(default)]
    format: u32,
    #[serde(default)]
    devices: Vec<Device>,
    #[serde(default)]
    bindings: Vec<Binding>,
}

impl LibraryFile {
    fn device_at(&self, interface: &str, node: u8) -> Option<&Device> {
        let binding = self
            .bindings
            .iter()
            .find(|item| item.interface == interface && item.node == node)?;
        self.devices.iter().find(|item| item.id == binding.device)
    }

    fn device_with_identity(&self, vendor: Option<u32>, product: Option<u32>) -> Option<&Device> {
        let vendor = vendor.filter(|value| *value != 0)?;
        let product = product.filter(|value| *value != 0)?;
        self.devices
            .iter()
            .find(|device| device.vendor_id == Some(vendor) && device.product_code == Some(product))
    }
}

fn already_registered(device: &Device) -> String {
    format!("设备「{}」已入库，请复用已有档案", device.name)
}

/// 设备库列表里附带 EDS 解析状态，不影响存储格式。
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    #[serde(flatten)]
    pub device: Device,
    /// EDS 解析出的对象数；没有 EDS 时为 null。
    pub objects: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eds_error: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct LibraryView {
    pub devices: Vec<DeviceView>,
    pub bindings: Vec<Binding>,
}

#[derive(Clone, Default)]
struct EdsStatus {
    objects: Option<usize>,
    error: Option<String>,
}

fn status_for(eds_dir: &Path, filename: &str) -> EdsStatus {
    let safe = Path::new(filename)
        .file_name()
        .and_then(|name| name.to_str())
        == Some(filename);
    if !safe {
        return EdsStatus {
            objects: None,
            error: Some("EDS 文件名不合法".into()),
        };
    }
    match fs::read(eds_dir.join(filename)) {
        Ok(bytes) => match eds::parse(&eds::decode(&bytes)) {
            Ok(parsed) => EdsStatus {
                objects: Some(parsed.entries.len()),
                error: None,
            },
            Err(error) => EdsStatus {
                objects: None,
                error: Some(error),
            },
        },
        Err(error) => EdsStatus {
            objects: None,
            error: Some(format!("读取 EDS 失败：{error}")),
        },
    }
}

fn status_map(eds_dir: &Path, library: &LibraryFile) -> HashMap<String, EdsStatus> {
    library
        .devices
        .iter()
        .filter_map(|device| {
            device
                .eds
                .as_deref()
                .map(|eds| (device.id.clone(), status_for(eds_dir, eds)))
        })
        .collect()
}

fn build_view(library: &LibraryFile, status: &HashMap<String, EdsStatus>) -> LibraryView {
    LibraryView {
        devices: library
            .devices
            .iter()
            .map(|device| {
                let state = status.get(&device.id).cloned().unwrap_or_default();
                DeviceView {
                    device: device.clone(),
                    objects: state.objects,
                    eds_error: state.error,
                }
            })
            .collect(),
        bindings: library.bindings.clone(),
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryView {
    pub device: Option<Device>,
    pub binding: Option<Binding>,
    pub entries: Vec<eds::EdsEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub struct DeviceStore {
    path: PathBuf,
    eds_dir: PathBuf,
    inner: Mutex<LibraryFile>,
    /// 按设备 ID 缓存 EDS 解析状态；启动和导入时刷新。
    status: Mutex<HashMap<String, EdsStatus>>,
}

impl DeviceStore {
    pub fn load(path: PathBuf, eds_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&eds_dir);
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            let _ = fs::create_dir_all(parent);
        }
        let mut library = match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<LibraryFile>(&text) {
                Ok(mut library) => {
                    library.format = 1;
                    library
                }
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "设备库解析失败，按空库启动");
                    LibraryFile::default()
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => LibraryFile::default(),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "读取设备库失败，按空库启动");
                LibraryFile::default()
            }
        };
        library.format = 1;
        // 0 不是有效身份码；旧文件里可能存着 0，读入后统一当“未知”。
        for device in &mut library.devices {
            device.vendor_id = device.vendor_id.filter(|value| *value != 0);
            device.product_code = device.product_code.filter(|value| *value != 0);
        }
        let status = status_map(&eds_dir, &library);
        Self {
            path,
            eds_dir,
            inner: Mutex::new(library),
            status: Mutex::new(status),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, LibraryFile> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn save(&self, library: &LibraryFile) -> Result<(), String> {
        let text = serde_json::to_string_pretty(library).map_err(|error| error.to_string())?;
        let temporary = self.path.with_extension("json.tmp");
        {
            let mut file =
                fs::File::create(&temporary).map_err(|error| format!("写入设备库失败：{error}"))?;
            file.write_all(text.as_bytes())
                .and_then(|()| file.write_all(b"\n"))
                .and_then(|()| file.sync_all())
                .map_err(|error| format!("写入设备库失败：{error}"))?;
        }
        if let Err(error) = fs::rename(&temporary, &self.path) {
            let _ = fs::remove_file(temporary);
            return Err(format!("替换设备库失败：{error}"));
        }
        Ok(())
    }

    pub fn find(&self, id: &str) -> Option<Device> {
        self.device(id)
    }

    pub fn list(&self) -> LibraryView {
        let library = self.lock();
        let status = self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        build_view(&library, &status)
    }

    /// 导出设备库：`devices.json` + 引用到的 EDS，打包成 zip。
    pub fn export_archive(&self) -> Result<Vec<u8>, String> {
        let library = self.lock();
        let text = serde_json::to_string_pretty(&*library).map_err(|error| error.to_string())?;
        let mut buffer = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buffer);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("devices.json", options)
                .map_err(|error| format!("打包设备库失败：{error}"))?;
            zip.write_all(text.as_bytes())
                .map_err(|error| format!("打包设备库失败：{error}"))?;
            let mut written = BTreeSet::new();
            for device in &library.devices {
                let Some(eds) = device.eds.as_deref() else {
                    continue;
                };
                if !written.insert(eds.to_owned()) {
                    continue;
                }
                if Path::new(eds).file_name().and_then(|name| name.to_str()) != Some(eds) {
                    continue;
                }
                match fs::read(self.eds_dir.join(eds)) {
                    Ok(data) => {
                        zip.start_file(format!("eds/{eds}"), options)
                            .map_err(|error| format!("打包 EDS 失败：{error}"))?;
                        zip.write_all(&data)
                            .map_err(|error| format!("打包 EDS 失败：{error}"))?;
                    }
                    Err(error) => return Err(format!("读取 EDS {eds} 失败：{error}")),
                }
            }
            zip.finish()
                .map_err(|error| format!("打包设备库失败：{error}"))?;
        }
        Ok(buffer.into_inner())
    }

    /// 导入设备库压缩包。**替换**当前整个设备库和绑定，不做合并。
    pub fn import_archive(&self, bytes: &[u8]) -> Result<LibraryView, String> {
        if bytes.len() > MAX_ARCHIVE_BYTES {
            return Err("设备库压缩包需在 64 MiB 以内".into());
        }
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
            .map_err(|error| format!("读取压缩包失败：{error}"))?;
        let mut library_text = None;
        let mut eds_files = HashMap::new();
        let mut total = 0usize;
        for index in 0..archive.len() {
            let entry = archive
                .by_index(index)
                .map_err(|error| format!("读取压缩包失败：{error}"))?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().to_owned();
            let size = usize::try_from(entry.size()).map_err(|_| "压缩包解压后过大")?;
            total = total.saturating_add(size);
            if total > MAX_ARCHIVE_BYTES {
                return Err("压缩包解压后过大".into());
            }
            if name == "devices.json" {
                if library_text.is_some() {
                    return Err("压缩包里有重复的 devices.json".into());
                }
                let mut text = String::new();
                entry
                    .take(size as u64 + 1)
                    .read_to_string(&mut text)
                    .map_err(|error| format!("读取 devices.json 失败：{error}"))?;
                if text.len() != size {
                    return Err("devices.json 与压缩包声明的大小不符".into());
                }
                library_text = Some(text);
            } else if let Some(rest) = name.strip_prefix("eds/") {
                let safe = !rest.is_empty()
                    && Path::new(rest).file_name().and_then(|file| file.to_str()) == Some(rest);
                if !safe {
                    return Err(format!("压缩包里含非法 EDS 路径：{name}"));
                }
                if size > eds::MAX_EDS_BYTES {
                    return Err(format!("EDS 过大：{rest}"));
                }
                let mut data = Vec::with_capacity(size);
                entry
                    .take(size as u64 + 1)
                    .read_to_end(&mut data)
                    .map_err(|error| format!("读取 EDS {rest} 失败：{error}"))?;
                if data.len() != size {
                    return Err(format!("EDS {rest} 与压缩包声明的大小不符"));
                }
                if eds_files.insert(rest.to_owned(), data).is_some() {
                    return Err(format!("压缩包里有重复的 EDS：{rest}"));
                }
            }
        }
        let text = library_text.ok_or_else(|| "压缩包里没有 devices.json".to_string())?;
        let mut next: LibraryFile = serde_json::from_str(&text)
            .map_err(|error| format!("devices.json 解析失败：{error}"))?;
        next.format = 1;
        let ids: BTreeSet<String> = next
            .devices
            .iter()
            .map(|device| device.id.clone())
            .collect();
        if ids.len() != next.devices.len() {
            return Err("设备库里有重复设备 ID".into());
        }
        if let Some(binding) = next
            .bindings
            .iter()
            .find(|binding| !ids.contains(&binding.device))
        {
            return Err(format!("绑定引用了不存在的设备 {}", binding.device));
        }
        let mut referenced = BTreeSet::new();
        let mut status = HashMap::new();
        for device in &next.devices {
            if let Some(eds) = device.eds.as_deref() {
                if Path::new(eds).file_name().and_then(|name| name.to_str()) != Some(eds) {
                    return Err(format!("设备 {} 的 EDS 文件名不合法", device.id));
                }
                let data = eds_files
                    .get(eds)
                    .ok_or_else(|| format!("压缩包里缺少 EDS：{eds}"))?;
                let parsed = eds::parse(&eds::decode(data))
                    .map_err(|error| format!("EDS {eds} 解析失败：{error}"))?;
                status.insert(
                    device.id.clone(),
                    EdsStatus {
                        objects: Some(parsed.entries.len()),
                        error: None,
                    },
                );
                referenced.insert(eds.to_owned());
            }
        }
        let mut library = self.lock();
        let mut staged = Vec::new();
        let result = (|| {
            fs::create_dir_all(&self.eds_dir)
                .map_err(|error| format!("创建 EDS 目录失败：{error}"))?;
            let mut filenames = HashMap::new();
            for name in referenced {
                let filename = stage_eds(&self.eds_dir, &name, &eds_files[&name], &mut staged)
                    .map_err(|error| format!("保存 EDS {name} 失败：{error}"))?;
                filenames.insert(name, filename);
            }
            for device in &mut next.devices {
                if let Some(name) = &mut device.eds {
                    *name = filenames[name].clone();
                }
                device.vendor_id = device.vendor_id.filter(|value| *value != 0);
                device.product_code = device.product_code.filter(|value| *value != 0);
            }
            if !staged.is_empty() {
                File::open(&self.eds_dir)
                    .and_then(|dir| dir.sync_all())
                    .map_err(|error| format!("同步 EDS 目录失败：{error}"))?;
            }
            // 先写入新 EDS，原文件保持可用。替换 JSON 后，新文件才对设备库可见。
            self.save(&next)
        })();
        if let Err(error) = result {
            for path in staged {
                if let Err(error) = fs::remove_file(&path) {
                    tracing::warn!(%error, path = %path.display(), "清理未提交的 EDS 失败");
                }
            }
            return Err(error);
        }
        *library = next;
        let view = build_view(&library, &status);
        *self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = status;
        Ok(view)
    }

    pub fn binding(&self, interface: &str, node: u8) -> Option<Binding> {
        self.lock()
            .bindings
            .iter()
            .find(|binding| binding.interface == interface && binding.node == node)
            .cloned()
    }

    /// 节点已绑定的设备；供节点信息显示设备库里的名称。
    pub fn bound_device(&self, interface: &str, node: u8) -> Option<Device> {
        self.resolve_binding(interface, node)
            .and_then(|(_, device)| device)
    }

    fn resolve_binding(&self, interface: &str, node: u8) -> Option<(Binding, Option<Device>)> {
        let library = self.lock();
        let binding = library
            .bindings
            .iter()
            .find(|binding| binding.interface == interface && binding.node == node)?;
        let device = library
            .devices
            .iter()
            .find(|device| device.id == binding.device);
        Some((binding.clone(), device.cloned()))
    }

    fn device(&self, id: &str) -> Option<Device> {
        self.lock()
            .devices
            .iter()
            .find(|device| device.id == id)
            .cloned()
    }

    pub fn match_identity(&self, vendor_id: u32, product_code: u32) -> Option<Device> {
        self.lock()
            .device_with_identity(Some(vendor_id), Some(product_code))
            .cloned()
    }

    /// 自动匹配只补空缺，不覆盖人工绑定。
    pub fn bind_if_absent(&self, interface: &str, node: u8, device: &Device) {
        let mut library = self.lock();
        if !library.devices.iter().any(|current| {
            current.id == device.id
                && current.vendor_id == device.vendor_id
                && current.product_code == device.product_code
        }) || library
            .bindings
            .iter()
            .any(|binding| binding.interface == interface && binding.node == node)
        {
            return;
        }
        library.bindings.push(Binding {
            interface: interface.to_owned(),
            node,
            device: device.id.clone(),
            note: String::new(),
            confirmed: false,
        });
        if let Err(error) = self.save(&library) {
            tracing::warn!(%error, "保存自动绑定失败");
        } else {
            tracing::info!(%interface, node, device = %device.id, "按身份自动绑定设备");
        }
    }

    /// 应用模板时同步 `devices` 段：设备存在才建绑定，缺失只记日志。
    pub fn sync_template(&self, interface: Option<&str>, refs: &[DeviceRef]) {
        let Some(interface) = interface else { return };
        if refs.is_empty() {
            return;
        }
        let mut library = self.lock();
        let mut changed = false;
        for reference in refs {
            if !(1..=127).contains(&reference.node) {
                continue;
            }
            if !library
                .devices
                .iter()
                .any(|device| device.id == reference.device)
            {
                tracing::warn!(device = %reference.device, node = reference.node, "模板引用的设备不在设备库");
                continue;
            }
            match library
                .bindings
                .iter_mut()
                .find(|binding| binding.interface == interface && binding.node == reference.node)
            {
                Some(binding) => {
                    if binding.device != reference.device {
                        binding.device = reference.device.clone();
                        // 换了设备，原有的人工确认不再适用。
                        binding.confirmed = false;
                        changed = true;
                    }
                    if binding.note != reference.note {
                        binding.note = reference.note.clone();
                        changed = true;
                    }
                }
                None => {
                    library.bindings.push(Binding {
                        interface: interface.to_owned(),
                        node: reference.node,
                        device: reference.device.clone(),
                        note: reference.note.clone(),
                        confirmed: false,
                    });
                    changed = true;
                }
            }
        }
        if changed {
            if let Err(error) = self.save(&library) {
                tracing::warn!(%error, "同步模板设备绑定失败");
            }
        }
    }

    fn unique_id(library: &LibraryFile, desired: &str) -> String {
        let used: BTreeSet<String> = library.devices.iter().map(|d| d.id.clone()).collect();
        let base = {
            let cleaned: String = desired
                .chars()
                .map(|ch| {
                    if ch.is_control()
                        || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                    {
                        '_'
                    } else {
                        ch
                    }
                })
                .collect();
            let cleaned = cleaned.trim().trim_matches('.');
            let cleaned = cleaned.chars().take(64).collect::<String>();
            let cleaned = cleaned.trim().to_owned();
            if cleaned.is_empty() {
                "device".to_owned()
            } else {
                cleaned
            }
        };
        if !used.contains(&base) {
            return base;
        }
        let mut suffix = 2;
        loop {
            let candidate = format!("{base}-{suffix}");
            if !used.contains(&candidate) {
                return candidate;
            }
            suffix += 1;
        }
    }

    fn write_eds(&self, id: &str, text: &str) -> Result<String, String> {
        fs::create_dir_all(&self.eds_dir).map_err(|error| format!("创建 EDS 目录失败：{error}"))?;
        let name = format!("{id}.eds");
        let path = self.eds_dir.join(&name);
        let temporary = self.eds_dir.join(format!("{id}.eds.tmp"));
        fs::write(&temporary, text.as_bytes())
            .map_err(|error| format!("写入 EDS 失败：{error}"))?;
        fs::rename(&temporary, &path).map_err(|error| format!("替换 EDS 失败：{error}"))?;
        Ok(name)
    }

    /// 显式选择设备或已绑定节点时更新 EDS，其他导入只新建档案。
    #[allow(clippy::too_many_arguments)]
    pub fn import_eds(
        &self,
        filename: &str,
        text: &str,
        name: Option<&str>,
        device_id: Option<&str>,
        node: Option<u8>,
        interface: Option<&str>,
    ) -> Result<(Device, Vec<eds::EdsEntry>), String> {
        if text.len() > eds::MAX_EDS_BYTES {
            return Err("EDS 文件大小需在 4 MiB 以内".into());
        }
        let parsed = eds::parse(text)?;

        let mut library = self.lock();
        let existing = match device_id {
            Some(id) => Some(
                library
                    .devices
                    .iter()
                    .find(|device| device.id == id)
                    .ok_or("设备不存在")?,
            ),
            None => interface
                .zip(node)
                .and_then(|(interface, node)| library.device_at(interface, node)),
        };
        if existing.is_none() {
            let duplicate = library
                .device_with_identity(parsed.device.vendor_id, parsed.device.product_id)
                .or_else(|| {
                    library.devices.iter().find(|device| {
                        device.eds.as_deref().is_some_and(|name| {
                            Path::new(name).file_name().and_then(|file| file.to_str()) == Some(name)
                                && fs::read(self.eds_dir.join(name))
                                    .is_ok_and(|bytes| eds::decode(&bytes).lines().eq(text.lines()))
                        })
                    })
                });
            if let Some(device) = duplicate {
                return Err(already_registered(device));
            }
        }
        let mut device = existing.cloned().unwrap_or_default();
        if device.id.is_empty() {
            let fallback = name
                .map(str::to_owned)
                .or_else(|| parsed.device.product_name.clone())
                .or_else(|| {
                    Path::new(filename)
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| "device".to_owned());
            device.id = Self::unique_id(&library, &fallback);
        }
        if let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) {
            device.name = name.to_owned();
        }
        if device.name.is_empty() {
            device.name = parsed
                .device
                .product_name
                .clone()
                .unwrap_or_else(|| device.id.clone());
        }
        device.vendor_name = parsed.device.vendor_name.clone();
        device.product_name = parsed.device.product_name.clone();
        device.vendor_id = parsed
            .device
            .vendor_id
            .filter(|value| *value != 0)
            .or(device.vendor_id);
        device.product_code = parsed
            .device
            .product_id
            .filter(|value| *value != 0)
            .or(device.product_code);
        device.revision = parsed.device.revision;
        let eds_file = self.write_eds(&device.id, text)?;
        device.eds = Some(eds_file);
        let entries = parsed.entries.clone();

        // 有新身份码时，同名旧条目可能来自上一次导入，先去掉重复 id。
        library.devices.retain(|item| item.id != device.id);
        library.devices.push(device.clone());
        if let (Some(interface), Some(node)) = (interface, node) {
            // 同节点已有绑定时保留备注和人工确认，只更新设备 ID。
            match library
                .bindings
                .iter_mut()
                .find(|binding| binding.interface == interface && binding.node == node)
            {
                Some(binding) => binding.device = device.id.clone(),
                None => library.bindings.push(Binding {
                    interface: interface.to_owned(),
                    node,
                    device: device.id.clone(),
                    note: String::new(),
                    confirmed: false,
                }),
            }
        }
        self.save(&library)?;
        self.status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                device.id.clone(),
                EdsStatus {
                    objects: Some(entries.len()),
                    error: None,
                },
            );
        tracing::info!(device = %device.id, %filename, "导入 EDS 并更新设备库");
        Ok((device, entries))
    }

    /// 发现未知设备时先存身份/名称；EDS 可以之后再更新。
    #[allow(clippy::too_many_arguments)]
    pub fn create_device(
        &self,
        name: &str,
        identity: diagnostics::Identity,
        revision: Option<u32>,
        device_type: Option<u32>,
        note: &str,
        interface: &str,
        node: u8,
    ) -> Result<Device, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("设备名称不能为空".into());
        }
        let mut library = self.lock();
        let existing = library
            .device_at(interface, node)
            .or_else(|| library.device_with_identity(identity.vendor_id, identity.product_code));
        if let Some(device) = existing {
            return Err(already_registered(device));
        }
        let id = Self::unique_id(&library, name);
        let device = Device {
            id: id.clone(),
            name: name.to_owned(),
            vendor_name: None,
            product_name: None,
            vendor_id: identity.vendor_id,
            product_code: identity.product_code,
            revision,
            device_type,
            eds: None,
            note: note.to_owned(),
        };
        library.devices.push(device.clone());
        library
            .bindings
            .retain(|binding| !(binding.interface == interface && binding.node == node));
        library.bindings.push(Binding {
            interface: interface.to_owned(),
            node,
            device: id,
            note: String::new(),
            confirmed: false,
        });
        self.save(&library)?;
        Ok(device)
    }

    /// 人工确认/取消确认某节点的设备绑定。
    pub fn confirm_binding(
        &self,
        interface: &str,
        node: u8,
        confirmed: bool,
    ) -> Result<(), String> {
        let mut library = self.lock();
        let Some(binding) = library
            .bindings
            .iter_mut()
            .find(|binding| binding.interface == interface && binding.node == node)
        else {
            return Err("该节点还没有绑定设备".into());
        };
        if binding.confirmed == confirmed {
            return Ok(());
        }
        binding.confirmed = confirmed;
        self.save(&library)
    }

    pub fn resolve(&self, interface: &str, node: u8) -> DictionaryView {
        let Some((binding, device)) = self.resolve_binding(interface, node) else {
            return DictionaryView {
                device: None,
                binding: None,
                entries: Vec::new(),
                error: None,
            };
        };
        let Some(device) = device else {
            return DictionaryView {
                device: None,
                binding: Some(binding),
                entries: Vec::new(),
                error: Some("绑定的设备不在设备库".into()),
            };
        };
        let Some(eds_file) = device.eds.clone() else {
            return DictionaryView {
                device: Some(device),
                binding: Some(binding),
                entries: Vec::new(),
                error: Some("设备还没有 EDS".into()),
            };
        };
        if Path::new(&eds_file)
            .file_name()
            .and_then(|name| name.to_str())
            != Some(eds_file.as_str())
        {
            return DictionaryView {
                device: Some(device),
                binding: Some(binding),
                entries: Vec::new(),
                error: Some("EDS 文件名不合法".into()),
            };
        }
        match fs::read(self.eds_dir.join(&eds_file)) {
            Ok(bytes) => match eds::parse(&eds::decode(&bytes)) {
                Ok(parsed) => DictionaryView {
                    device: Some(device),
                    binding: Some(binding),
                    entries: parsed.entries,
                    error: None,
                },
                Err(error) => DictionaryView {
                    device: Some(device),
                    binding: Some(binding),
                    entries: Vec::new(),
                    error: Some(error),
                },
            },
            Err(error) => DictionaryView {
                device: Some(device),
                binding: Some(binding),
                entries: Vec::new(),
                error: Some(format!("读取 EDS 失败：{error}")),
            },
        }
    }
}

fn stage_eds(
    directory: &Path,
    original: &str,
    bytes: &[u8],
    staged: &mut Vec<PathBuf>,
) -> io::Result<String> {
    static NEXT_IMPORT: AtomicU64 = AtomicU64::new(0);
    let mut name = original.to_owned();
    loop {
        let path = directory.join(&name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                staged.push(path);
                file.write_all(bytes)?;
                file.sync_all()?;
                return Ok(name);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if path
                    .symlink_metadata()
                    .is_ok_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64)
                    && fs::read(path).is_ok_and(|existing| existing == bytes)
                {
                    return Ok(name);
                }
                let suffix = NEXT_IMPORT.fetch_add(1, Ordering::Relaxed);
                name = format!(".station-import-{}-{suffix}.eds", std::process::id());
            }
            Err(error) => return Err(error),
        }
    }
}

fn interface(state: &AppState) -> Option<String> {
    state
        .snapshot
        .lock()
        .ok()
        .and_then(|snapshot| snapshot.interface.clone())
}

fn require_local(state: &AppState, action: &str) -> Result<(), ApiError> {
    if state.args.listen.ip().is_loopback() {
        Ok(())
    } else {
        Err((StatusCode::FORBIDDEN, format!("请通过本机监听地址{action}")))
    }
}

fn internal(error: impl ToString) -> ApiError {
    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}

pub async fn list(State(state): State<AppState>) -> Json<LibraryView> {
    Json(state.devices.list())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateDeviceRequest {
    name: String,
    #[serde(default)]
    revision: Option<u32>,
    #[serde(default)]
    device_type: Option<u32>,
    #[serde(default)]
    note: String,
    node: u8,
    interface: Option<String>,
    generation: Option<u64>,
}

/// 发现未知设备时保存身份；EDS 之后再通过 import 更新。
pub async fn create(
    State(state): State<AppState>,
    Json(request): Json<CreateDeviceRequest>,
) -> Result<Json<Device>, ApiError> {
    require_local(&state, "保存设备")?;
    let control = state.control.clone().try_lock_owned().map_err(|_| {
        (
            StatusCode::CONFLICT,
            "有 CAN 操作正在执行，请稍后再试".into(),
        )
    })?;
    let device = tokio::task::spawn_blocking(move || {
        let _control = control;
        let (interface, presence) = diagnostics::online_node(
            &state,
            request.node,
            request.interface.as_deref(),
            request.generation,
        )?;
        state
            .devices
            .create_device(
                &request.name,
                presence.identity.unwrap_or_default(),
                request.revision,
                request.device_type,
                &request.note,
                &interface,
                request.node,
            )
            .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))
    })
    .await
    .map_err(internal)??;
    tracing::info!(device = %device.id, "保存设备到设备库");
    Ok(Json(device))
}

#[derive(Deserialize)]
pub struct ImportRequest {
    filename: String,
    eds: String,
    #[serde(default)]
    name: Option<String>,
    /// 指定时更新这台已有设备，否则按节点绑定/身份匹配/新建。
    #[serde(default)]
    device: Option<String>,
    /// 导入后把该节点绑定到这台设备。
    #[serde(default)]
    node: Option<u8>,
}

pub async fn import(
    State(state): State<AppState>,
    Json(request): Json<ImportRequest>,
) -> Result<Json<Device>, ApiError> {
    require_local(&state, "更新 EDS")?;
    if let Some(node) = request.node {
        if !(1..=127).contains(&node) {
            return Err((
                StatusCode::UNPROCESSABLE_ENTITY,
                "节点 ID 需在 1–127".into(),
            ));
        }
    }
    let interface = interface(&state);
    let devices = state.devices.clone();
    let (device, _) = tokio::task::spawn_blocking(move || {
        devices.import_eds(
            &request.filename,
            &request.eds,
            request.name.as_deref(),
            request.device.as_deref(),
            request.node,
            interface.as_deref(),
        )
    })
    .await
    .map_err(internal)?
    .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    Ok(Json(device))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpectedDevice {
    node: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation: Option<u64>,
    device: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_name: Option<String>,
    note: String,
    online: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    period_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_vendor_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_product_code: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actual_vendor_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actual_product_code: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bound_device: Option<String>,
    /// ok / offline / mismatch / unknown / missing
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceStatusView {
    interface: Option<String>,
    devices: Vec<ExpectedDevice>,
}

/// 当前工程 `devices` 段里的设备在总线上的状态：
/// 档案是否存在、节点是否在线、在线设备的身份是否与档案一致。
pub async fn expected_status(State(state): State<AppState>) -> Json<DeviceStatusView> {
    let (interface, refs) = {
        let snapshot = state.snapshot.lock();
        match snapshot {
            Ok(snapshot) => (
                snapshot.interface.clone(),
                snapshot
                    .project
                    .as_ref()
                    .map(|project| project.devices.clone())
                    .unwrap_or_default(),
            ),
            Err(_) => (None, Vec::new()),
        }
    };
    let timeout = Duration::from_millis(state.args.heartbeat_timeout_ms);
    let presences = {
        let monitor = state.monitor.lock().ok();
        refs.iter()
            .map(|reference| {
                monitor
                    .as_ref()
                    .and_then(|m| m.presence(reference.node, timeout))
            })
            .collect::<Vec<_>>()
    };
    let devices = refs
        .iter()
        .zip(presences)
        .map(|(reference, presence)| {
            let expected = state.devices.find(&reference.device);
            let identity = presence.and_then(|presence| presence.identity);
            let online = presence.is_some_and(|presence| presence.online);
            let binding = interface
                .as_deref()
                .and_then(|interface| state.devices.binding(interface, reference.node));
            let bound = binding.as_ref().map(|binding| binding.device.clone());
            let manual = binding
                .as_ref()
                .is_some_and(|binding| binding.confirmed && binding.device == reference.device);
            let expected_vendor = expected.as_ref().and_then(|device| device.vendor_id);
            let expected_product = expected.as_ref().and_then(|device| device.product_code);
            let actual_vendor = identity.and_then(|identity| identity.vendor_id);
            let actual_product = identity.and_then(|identity| identity.product_code);
            let status = if expected.is_none() {
                "missing"
            } else if !online {
                "offline"
            } else {
                match (
                    expected_vendor,
                    expected_product,
                    actual_vendor,
                    actual_product,
                ) {
                    (Some(ev), Some(ep), Some(av), Some(ap)) if ev == av && ep == ap => "ok",
                    (Some(_), Some(_), Some(_), Some(_)) => "mismatch",
                    _ if manual => "confirmed",
                    _ => "unknown",
                }
            };
            let detail = match &bound {
                Some(bound) if bound != &reference.device => {
                    Some(format!("当前绑定到设备 {bound}"))
                }
                _ if status == "confirmed" => Some("人工确认（设备未提供可比对的身份码）".into()),
                _ => None,
            };
            ExpectedDevice {
                node: reference.node,
                generation: presence.map(|presence| presence.generation),
                device: reference.device.clone(),
                device_name: expected.as_ref().map(|device| device.name.clone()),
                note: reference.note.clone(),
                online,
                state: presence.map(|presence| crate::diagnostics::nmt_label(presence.state)),
                period_ms: presence.and_then(|presence| presence.period_ms),
                expected_vendor_id: expected_vendor,
                expected_product_code: expected_product,
                actual_vendor_id: actual_vendor,
                actual_product_code: actual_product,
                bound_device: bound,
                status,
                detail,
            }
        })
        .collect();
    Json(DeviceStatusView { interface, devices })
}

pub async fn export_archive(State(state): State<AppState>) -> Result<Response, ApiError> {
    let devices = state.devices.clone();
    let bytes = tokio::task::spawn_blocking(move || devices.export_archive())
        .await
        .map_err(internal)?
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error))?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/zip"),
            ),
            (
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment; filename=\"device-library.zip\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

/// 请求体是 zip 原始字节，不是 JSON。导入会替换整个设备库。
pub async fn import_archive(
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Json<LibraryView>, ApiError> {
    require_local(&state, "导入设备库")?;
    if body.len() > MAX_ARCHIVE_BYTES {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            "设备库压缩包需在 64 MiB 以内".into(),
        ));
    }
    let devices = state.devices.clone();
    let view = tokio::task::spawn_blocking(move || devices.import_archive(&body))
        .await
        .map_err(internal)?
        .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    Ok(Json(view))
}

#[derive(Deserialize)]
pub struct BindRequest {
    node: u8,
    device: String,
    #[serde(default)]
    note: String,
}

pub async fn bind(
    State(state): State<AppState>,
    Json(request): Json<BindRequest>,
) -> Result<StatusCode, ApiError> {
    require_local(&state, "绑定设备")?;
    let Some(interface) = interface(&state) else {
        return Err((StatusCode::CONFLICT, "请先连接 CAN 接口".into()));
    };
    if !(1..=127).contains(&request.node) {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            "节点 ID 需在 1–127".into(),
        ));
    }
    let devices = state.devices.clone();
    tokio::task::spawn_blocking(move || {
        let mut library = devices.lock();
        if !library
            .devices
            .iter()
            .any(|device| device.id == request.device)
        {
            return Err("设备不在设备库".to_string());
        }
        let confirmed = library
            .bindings
            .iter()
            .find(|binding| binding.interface == interface && binding.node == request.node)
            .is_some_and(|binding| binding.confirmed && binding.device == request.device);
        library
            .bindings
            .retain(|binding| !(binding.interface == interface && binding.node == request.node));
        library.bindings.push(Binding {
            interface: interface.clone(),
            node: request.node,
            device: request.device.clone(),
            note: request.note.clone(),
            confirmed,
        });
        devices.save(&library)
    })
    .await
    .map_err(internal)?
    .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmRequest {
    node: u8,
    #[serde(default = "default_true")]
    confirmed: bool,
}

fn default_true() -> bool {
    true
}

/// 身份码读不到时，由人工确认/取消确认节点与设备的对应关系。
pub async fn confirm(
    State(state): State<AppState>,
    Json(request): Json<ConfirmRequest>,
) -> Result<StatusCode, ApiError> {
    require_local(&state, "确认设备绑定")?;
    let Some(interface) = interface(&state) else {
        return Err((StatusCode::CONFLICT, "请先连接 CAN 接口".into()));
    };
    if !(1..=127).contains(&request.node) {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            "节点 ID 需在 1–127".into(),
        ));
    }
    let devices = state.devices.clone();
    tokio::task::spawn_blocking(move || {
        devices.confirm_binding(&interface, request.node, request.confirmed)
    })
    .await
    .map_err(internal)?
    .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    tracing::info!(
        node = request.node,
        confirmed = request.confirmed,
        "更新设备绑定的确认状态"
    );
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct NodeQuery {
    node: u8,
}

pub async fn unbind(
    State(state): State<AppState>,
    Json(request): Json<NodeQuery>,
) -> Result<StatusCode, ApiError> {
    require_local(&state, "解除设备绑定")?;
    let Some(interface) = interface(&state) else {
        return Err((StatusCode::CONFLICT, "请先连接 CAN 接口".into()));
    };
    let devices = state.devices.clone();
    tokio::task::spawn_blocking(move || {
        let mut library = devices.lock();
        let before = library.bindings.len();
        library
            .bindings
            .retain(|binding| !(binding.interface == interface && binding.node == request.node));
        if library.bindings.len() == before {
            return Ok(());
        }
        devices.save(&library)
    })
    .await
    .map_err(internal)?
    .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDeviceRequest {
    name: String,
    #[serde(default)]
    note: String,
}

pub async fn update_device(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(request): Json<UpdateDeviceRequest>,
) -> Result<Json<Device>, ApiError> {
    require_local(&state, "修改设备")?;
    let name = request.name.trim().to_owned();
    if name.is_empty() {
        return Err((StatusCode::UNPROCESSABLE_ENTITY, "设备名称不能为空".into()));
    }
    let note = request.note.trim().to_owned();
    let devices = state.devices.clone();
    let target = id.clone();
    let device = tokio::task::spawn_blocking(move || -> Result<Device, String> {
        let mut library = devices.lock();
        let Some(device) = library
            .devices
            .iter_mut()
            .find(|device| device.id == target)
        else {
            return Err("设备不存在".into());
        };
        device.name = name;
        device.note = note;
        let device = device.clone();
        devices.save(&library)?;
        Ok(device)
    })
    .await
    .map_err(internal)?
    .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    tracing::info!(device = %id, "修改设备信息");
    Ok(Json(device))
}

/// 删除设备档案、它的绑定和 EDS 文件。
pub async fn remove_device(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<StatusCode, ApiError> {
    require_local(&state, "删除设备")?;
    let devices = state.devices.clone();
    let target = id.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut library = devices.lock();
        let Some(index) = library
            .devices
            .iter()
            .position(|device| device.id == target)
        else {
            return Err("设备不存在".into());
        };
        let device = library.devices.remove(index);
        library
            .bindings
            .retain(|binding| binding.device != device.id);
        let eds_path = device.eds.and_then(|name| {
            let safe =
                Path::new(&name).file_name().and_then(|file| file.to_str()) == Some(name.as_str());
            let shared = library
                .devices
                .iter()
                .any(|other| other.eds.as_deref() == Some(&name));
            (safe && !shared).then(|| devices.eds_dir.join(&name))
        });
        devices.save(&library)?;
        devices
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&device.id);
        if let Some(path) = eds_path {
            if let Err(error) = fs::remove_file(&path) {
                if error.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(%error, path = %path.display(), "删除设备 EDS 失败");
                }
            }
        }
        Ok(())
    })
    .await
    .map_err(internal)?
    .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error))?;
    tracing::info!(device = %id, "删除设备");
    Ok(StatusCode::NO_CONTENT)
}

pub async fn dictionary(
    State(state): State<AppState>,
    Query(request): Query<NodeQuery>,
) -> Result<Json<DictionaryView>, ApiError> {
    let Some(interface) = interface(&state) else {
        return Ok(Json(DictionaryView {
            device: None,
            binding: None,
            entries: Vec::new(),
            error: None,
        }));
    };
    let devices = state.devices.clone();
    let view = tokio::task::spawn_blocking(move || devices.resolve(&interface, request.node))
        .await
        .map_err(internal)?;
    Ok(Json(view))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("station-devices-{name}-{}", std::process::id()))
    }

    #[test]
    fn import_binds_and_persists() {
        let root = workspace("import");
        let _ = fs::remove_dir_all(&root);
        let store = DeviceStore::load(root.join("devices.json"), root.join("eds"));
        let eds = "[DeviceInfo]\nVendorNumber=0x10\nProductNumber=0x20\nProductName=\"X\"\n\
            [1000]\nDataType=7\nAccessType=ro\n";
        let (device, entries) = store
            .import_eds("x.eds", eds, None, None, Some(16), Some("vcan0"))
            .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(store.binding("vcan0", 16).unwrap().device, device.id);
        assert_eq!(store.match_identity(0x10, 0x20).unwrap().id, device.id);
        assert_eq!(store.resolve("vcan0", 16).entries.len(), 1);

        let reloaded = DeviceStore::load(root.join("devices.json"), root.join("eds"));
        assert_eq!(reloaded.binding("vcan0", 16).unwrap().device, device.id);
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod archive_tests {
    use super::*;

    #[test]
    fn archive_round_trip() {
        let root =
            std::env::temp_dir().join(format!("station-devices-archive-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let source = DeviceStore::load(root.join("devices.json"), root.join("eds"));
        let text = "[DeviceInfo]\nVendorNumber=0x11\nProductNumber=0x22\nProductName=\"A\"\n\
            [1000]\nDataType=7\nAccessType=ro\n";
        let (device, _) = source
            .import_eds("a.eds", text, None, None, Some(16), Some("vcan0"))
            .unwrap();
        let archive = source.export_archive().unwrap();
        let target = DeviceStore::load(root.join("other.json"), root.join("other-eds"));
        let view = target.import_archive(&archive).unwrap();
        assert_eq!(view.devices.len(), 1);
        assert_eq!(view.bindings.len(), 1);
        assert_eq!(view.devices[0].device.id, device.id);
        assert_eq!(view.devices[0].objects, Some(1));
        assert_eq!(target.resolve("vcan0", 16).entries.len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn archive_commit_failure_preserves_existing_eds_and_live_library() {
        let root =
            std::env::temp_dir().join(format!("station-devices-rollback-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let source = DeviceStore::load(root.join("source.json"), root.join("source-eds"));
        let active_path = root.join("target.json");
        let eds_path = root.join("target-eds");
        let target = DeviceStore::load(active_path.clone(), eds_path.clone());
        let incoming = "[1000]\nParameterName=Incoming\nDataType=7\nAccessType=ro\n";
        let original = "[1000]\nParameterName=Original\nDataType=7\nAccessType=ro\n";
        source
            .import_eds("shared.eds", incoming, None, None, Some(17), Some("vcan0"))
            .unwrap();
        target
            .import_eds("shared.eds", original, None, None, Some(16), Some("vcan0"))
            .unwrap();
        let archive = source.export_archive().unwrap();

        let backup = root.join("saved-target.json");
        fs::rename(&active_path, &backup).unwrap();
        fs::create_dir(&active_path).unwrap();
        assert!(target.import_archive(&archive).is_err());
        assert_eq!(fs::read_dir(&eds_path).unwrap().count(), 1);
        assert_eq!(
            fs::read_to_string(eds_path.join("shared.eds")).unwrap(),
            original
        );
        assert_eq!(target.resolve("vcan0", 16).entries[0].name, "Original");
        assert!(target.binding("vcan0", 17).is_none());

        fs::remove_dir(&active_path).unwrap();
        fs::rename(backup, &active_path).unwrap();
        target.import_archive(&archive).unwrap();
        assert_eq!(
            fs::read_to_string(eds_path.join("shared.eds")).unwrap(),
            original
        );
        assert!(target.binding("vcan0", 16).is_none());
        assert_eq!(target.resolve("vcan0", 17).entries[0].name, "Incoming");
        let reloaded = DeviceStore::load(active_path, eds_path);
        assert_eq!(reloaded.resolve("vcan0", 17).entries[0].name, "Incoming");
        let _ = fs::remove_dir_all(&root);
    }
}
