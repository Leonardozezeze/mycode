//! 节点备注：按节点 ID 保存一段人工说明，落在一个 JSON 文件里。
//!
//! 设备自己不一定实现 0x1008，描述读不到时，备注是现场唯一能区分设备的手段。
//! 之所以放后端：备注要跨浏览器、跨刷新、跨服务重启保留，不能只存在页面里。

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
struct NotesFile {
    #[serde(default)]
    nodes: BTreeMap<u8, String>,
}

pub struct NoteStore {
    path: PathBuf,
    notes: Mutex<BTreeMap<u8, String>>,
}

impl NoteStore {
    /// 文件不存在或损坏时以空表启动；备注丢失不该阻止采集。
    pub fn load(path: PathBuf) -> Self {
        let notes = match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<NotesFile>(&text) {
                Ok(file) => file.nodes,
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "节点备注文件解析失败，按空表启动");
                    BTreeMap::new()
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "读取节点备注失败，按空表启动");
                BTreeMap::new()
            }
        };
        Self {
            path,
            notes: Mutex::new(notes),
        }
    }

    pub fn get(&self, node: u8) -> Option<String> {
        self.notes
            .lock()
            .ok()
            .and_then(|notes| notes.get(&node).cloned())
    }

    /// 空字符串等于删除备注。写盘失败会回滚内存里的改动并返回错误。
    pub fn set(&self, node: u8, note: &str) -> io::Result<()> {
        let note = note.trim();
        let mut notes = self
            .notes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = notes.get(&node).cloned();
        let next = note.is_empty();
        if next {
            notes.remove(&node);
        } else {
            notes.insert(node, note.to_owned());
        }
        if let Err(error) = write_file(&self.path, &notes) {
            match previous {
                Some(value) => notes.insert(node, value),
                None => notes.remove(&node),
            };
            return Err(error);
        }
        Ok(())
    }
}

fn write_file(path: &Path, notes: &BTreeMap<u8, String>) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let text = serde_json::to_string_pretty(&NotesFile {
        nodes: notes.clone(),
    })
    .map_err(io::Error::other)?;
    let temporary = path.with_extension("json.tmp");
    {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(text.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }
    fs::rename(&temporary, path)?;
    Ok(())
}
