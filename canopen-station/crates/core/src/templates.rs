//! 模板库：一个目录放多份工程 JSON，`default.json` 是启动默认模板。
//!
//! 启动不再需要 `--config`：服务会加载 `<templates>/default.json`；
//! 网页可以列出目录里的其它模板并应用，也可以把当前工程写回 default.json。

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::Serialize;
use station_protocol::{ProjectConfig, CURRENT_FORMAT};

/// 记录“启动时加载哪个模板”的指针文件，内容是一行模板文件名。
const DEFAULT_POINTER: &str = ".default";

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TemplateInfo {
    /// 文件名，也是应用/导出时用的 ID。
    pub id: String,
    pub name: String,
    pub signals: usize,
    pub charts: usize,
    pub commands: usize,
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub active: bool,
    #[serde(rename = "default")]
    pub is_default: bool,
}

#[derive(Clone)]
pub struct Templates {
    directory: PathBuf,
}

impl Templates {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    pub fn ensure(&self) -> io::Result<()> {
        fs::create_dir_all(&self.directory)
    }

    fn validate_id(id: &str) -> Result<(), String> {
        if id.is_empty()
            || !id.to_ascii_lowercase().ends_with(".json")
            || Path::new(id).file_name().and_then(|name| name.to_str()) != Some(id)
        {
            return Err("无效的模板名称".into());
        }
        Ok(())
    }

    pub fn path(&self, id: &str) -> Result<PathBuf, String> {
        Self::validate_id(id)?;
        Ok(self.directory.join(id))
    }

    /// 加载并校验模板；调用方负责把结果应用到运行时。
    pub fn load(&self, id: &str) -> Result<ProjectConfig, String> {
        let path = self.path(id)?;
        let project = ProjectConfig::load(&path)?;
        project.validate()?;
        Ok(project)
    }

    /// 启动时要加载的模板文件名；没有设置或文件已失效时返回 None。
    pub fn default_id(&self) -> Option<String> {
        let text = fs::read_to_string(self.directory.join(DEFAULT_POINTER)).ok()?;
        let id = text.trim();
        if Self::validate_id(id).is_err() {
            return None;
        }
        Some(id.to_owned())
    }

    /// 只改指针，不复制/覆盖模板内容。
    pub fn set_default(&self, id: &str) -> Result<(), String> {
        Self::validate_id(id)?;
        if !self.directory.join(id).is_file() {
            return Err("模板不存在".into());
        }
        self.ensure()
            .map_err(|error| format!("创建模板目录失败：{error}"))?;
        let target = self.directory.join(DEFAULT_POINTER);
        let temporary = self.directory.join(".default.tmp");
        {
            let mut file = fs::File::create(&temporary)
                .map_err(|error| format!("写入默认模板指针失败：{error}"))?;
            file.write_all(format!("{id}\n").as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(|error| format!("写入默认模板指针失败：{error}"))?;
        }
        fs::rename(&temporary, &target).map_err(|error| format!("替换默认模板指针失败：{error}"))
    }

    /// 删除模板后如果它是默认模板，要把指针一起清掉。
    pub fn clear_default(&self) -> Result<(), String> {
        match fs::remove_file(self.directory.join(DEFAULT_POINTER)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("清除默认模板指针失败：{error}")),
        }
    }

    /// 新建模板：`name` 只用来生成文件名和工程名，内容为空或导入的工程。
    pub fn create(
        &self,
        name: &str,
        project: Option<ProjectConfig>,
    ) -> Result<(String, ProjectConfig), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("模板名称不能为空".into());
        }
        // 用户可能顺手把 .json 也打进来，统一去掉再生成文件名。
        let base = if name.to_ascii_lowercase().ends_with(".json") {
            name[..name.len() - 5].trim_end()
        } else {
            name
        };
        if base.is_empty() {
            return Err("模板名称不能为空".into());
        }
        let stem = sanitize(base);
        if stem.is_empty() {
            return Err("模板名称不合法".into());
        }
        let id = format!("{stem}.json");
        let path = self.path(&id)?;
        if path.exists() {
            return Err(format!("模板 {id} 已存在"));
        }
        self.ensure()
            .map_err(|error| format!("创建模板目录失败：{error}"))?;
        let mut project = project.unwrap_or_default();
        project.format = CURRENT_FORMAT;
        project.name = base.to_owned();
        project.save(&path)?;
        Ok((id, project))
    }

    pub fn save(&self, id: &str, project: &ProjectConfig) -> Result<(), String> {
        let path = self.path(id)?;
        if !path.is_file() {
            return Err("模板不存在".into());
        }
        project.save(&path)
    }

    pub fn list(&self, default_id: Option<&str>) -> io::Result<Vec<TemplateInfo>> {
        let mut items = Vec::new();
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            let path = entry.path();
            let Ok(id) = entry.file_name().into_string() else {
                continue;
            };
            if !id.to_ascii_lowercase().ends_with(".json") || !path.is_file() {
                continue;
            }
            let parsed = ProjectConfig::load(&path).and_then(|project| {
                project.validate()?;
                Ok(project)
            });
            items.push(match parsed {
                Ok(project) => TemplateInfo {
                    id: id.clone(),
                    name: project.name.clone(),
                    signals: project.signals.len(),
                    charts: project.charts.len(),
                    commands: project.commands.len(),
                    valid: true,
                    error: None,
                    active: false,
                    is_default: default_id == Some(id.as_str()),
                },
                Err(error) => TemplateInfo {
                    id: id.clone(),
                    name: String::new(),
                    signals: 0,
                    charts: 0,
                    commands: 0,
                    valid: false,
                    error: Some(error),
                    active: false,
                    is_default: default_id == Some(id.as_str()),
                },
            });
        }
        // 默认模板排最前，其余按文件名。
        items.sort_by(|a, b| {
            b.is_default
                .cmp(&a.is_default)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(items)
    }
}

/// 把显示名变成安全的文件名主干：去掉路径分隔符/控制字符，限制长度。
fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.');
    cleaned
        .chars()
        .take(64)
        .collect::<String>()
        .trim()
        .to_owned()
}
