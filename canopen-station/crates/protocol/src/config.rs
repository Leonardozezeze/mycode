//! 工程配置：信号表 + 图表布局 + 状态卡 + 快捷指令，整体存成一份 JSON。
//!
//! JSON 约定：字段名 camelCase，`index`/`dataType`/命令 `node` 写成 `0x`
//! 十六进制字符串，空字段省略。这份文件是给人直接读写和版本管理的。
//!
//! 只有「工作台配置」这一层是本工程自己的；CiA 301 的类型与协议语义一律走
//! `canopen-rs`，不在这里重新发明。

use crate::heximpl;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// 配置文件格式版本。加字段不用动，改语义或删字段才需要 +1。
pub const CURRENT_FORMAT: u32 = 1;

// ── 枚举 ──────────────────────────────────────────────────────────────────

/// 信号来源。
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase")]
pub enum SignalSource {
    /// 手工通道，只用于占位或离线数据
    #[default]
    None,
    /// 由 TPDO 帧被动接收
    CanopenTpdo,
    /// 由上位机轮询 SDO 读取
    CanopenSdo,
    /// 由两路已换算的信号计算
    Derived,
}

impl SignalSource {
    pub fn is_canopen(self) -> bool {
        matches!(self, Self::CanopenTpdo | Self::CanopenSdo)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase")]
pub enum DerivedOperation {
    Add,
    Subtract,
    Multiply,
    Divide,
    AbsoluteDifference,
}

impl DerivedOperation {
    fn requires_matching_units(self) -> bool {
        matches!(self, Self::Add | Self::Subtract | Self::AbsoluteDifference)
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(untagged)]
pub enum DerivedOperand {
    Signal(String),
    Constant {
        value: f64,
        #[serde(default)]
        unit: String,
    },
}

impl DerivedOperand {
    pub fn signal_id(&self) -> Option<&str> {
        match self {
            Self::Signal(id) => Some(id),
            Self::Constant { .. } => None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct DerivedSignal {
    #[serde(alias = "leftSignalId")]
    pub left: DerivedOperand,
    #[serde(alias = "rightSignalId")]
    pub right: DerivedOperand,
    pub operation: DerivedOperation,
    #[serde(default = "default_max_skew_ms")]
    pub max_skew_ms: u32,
}

pub const fn default_max_skew_ms() -> u32 {
    100
}

impl DerivedSignal {
    pub fn uses(&self, signal_id: &str) -> bool {
        self.left.signal_id() == Some(signal_id) || self.right.signal_id() == Some(signal_id)
    }
}

/// 状态卡的统计方式。
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
pub enum StatusAggregate {
    #[default]
    #[serde(rename = "latest")]
    Latest,
    #[serde(rename = "average")]
    Average,
    #[serde(rename = "min")]
    Minimum,
    #[serde(rename = "max")]
    Maximum,
    #[serde(rename = "delta")]
    Delta,
}

/// 快捷指令类型。
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase")]
pub enum CommandKind {
    #[serde(rename = "sdoWrite")]
    SdoWrite,
    #[default]
    #[serde(rename = "sdoRead")]
    SdoRead,
    #[serde(rename = "rpdoSend")]
    RpdoSend,
    #[serde(rename = "nmt")]
    Nmt,
    #[serde(rename = "syncOnce")]
    SyncOnce,
    #[serde(rename = "syncStart")]
    SyncStart,
    #[serde(rename = "syncStop")]
    SyncStop,
    #[serde(rename = "uartText")]
    UartText,
    #[serde(rename = "uartHex")]
    UartHex,
    #[serde(rename = "sequence")]
    Sequence,
}

// ── 结构体 ────────────────────────────────────────────────────────────────

/// CANopen 侧的定位信息。`pdo` 是零基偏移（TPDO1 → 0），-1 表示未指定。
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase", default)]
pub struct SignalAddress {
    pub node: u8,
    pub pdo: i32,
    #[serde(with = "hex4", default)]
    #[ts(type = "string")]
    pub index: u16,
    pub subindex: u8,
    pub offset: u32,
    pub bits: u32,
}

/// `pdo` 的缺省值必须是 -1（未指定），不是 0。
/// 0 是合法值——它表示 TPDO1。手写 Default 而不是 derive，
/// 否则 serde 的缺省和 `Default::default()` 会给出两种不同的"空地址"。
impl Default for SignalAddress {
    fn default() -> Self {
        Self {
            node: 0,
            pdo: -1,
            index: 0,
            subindex: 0,
            offset: 0,
            bits: 0,
        }
    }
}

impl SignalAddress {
    pub fn is_valid(&self) -> bool {
        self.index != 0 && self.bits > 0
    }

    /// 显示文本，例如 `0x2000:00`。
    pub fn text(&self) -> String {
        if self.is_valid() {
            format!("0x{:04X}:{:02X}", self.index, self.subindex)
        } else {
            "—".to_string()
        }
    }
}

/// 数值到文字的映射，把设备上报的状态码显示成「待机/运行/故障」。
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct ValueMapping {
    pub value: f64,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
}

/// 一条信号定义：来源 + 换算 + 显示。**一个信号只在这里配置一次**，
/// 图表、状态卡、归档列都只引用它的 `id`。
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct SignalDefinition {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub unit: String,
    /// CSV/JSON 导出的 ASCII 列名；空则退回用 `id`
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(default)]
    pub source: SignalSource,
    #[serde(default)]
    #[serde(skip_serializing_if = "SignalAddress::is_default")]
    pub address: SignalAddress,
    /// CiA 301 类型码，写成 `0x0008` 这样的十六进制字符串；0 表示未知
    #[serde(with = "hex4", default)]
    #[ts(type = "string")]
    pub data_type: u16,
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default)]
    pub bias: f64,
    #[serde(default = "default_decimals")]
    pub decimals: u8,
    #[serde(default)]
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default = "default_true")]
    pub recorded: bool,
    #[serde(default)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub value_map: Vec<ValueMapping>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub derived: Option<DerivedSignal>,
}

impl SignalAddress {
    /// 全空地址不写进 JSON：非 CANopen 来源的信号没有对象地址，
    /// 写出来只会让人以为它绑了 0x0000:00。
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

fn default_scale() -> f64 {
    1.0
}
fn default_decimals() -> u8 {
    2
}
fn default_true() -> bool {
    true
}

/// 手写 Default 并复用上面那几个 `default_*` 函数：
/// serde 的「JSON 里省略该字段」和 Rust 的 `SignalDefinition::default()`
/// 必须给出同一个结果，否则 `..Default::default()` 构造出来的信号
/// 和从文件读进来的行为会不一样。
impl Default for SignalDefinition {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            unit: String::new(),
            key: String::new(),
            source: SignalSource::default(),
            address: SignalAddress::default(),
            data_type: 0,
            scale: default_scale(),
            bias: 0.0,
            decimals: default_decimals(),
            color: String::new(),
            visible: default_true(),
            recorded: default_true(),
            value_map: Vec::new(),
            derived: None,
        }
    }
}

/// 状态码匹配容差：值由 float 换算而来时会带微小误差，取最近的码值而不是精确比较。
const MAPPING_TOLERANCE: f64 = 0.5;

impl SignalDefinition {
    /// 原始值 → 工程量。
    pub fn apply_scale(&self, raw: f64) -> f64 {
        raw * self.scale + self.bias
    }

    /// 工程量 → 原始值，写 RPDO 时用。scale 为 0 时返回 0，不产生 inf/NaN。
    pub fn remove_scale(&self, value: f64) -> f64 {
        if self.scale.abs() < f64::EPSILON {
            0.0
        } else {
            (value - self.bias) / self.scale
        }
    }

    pub fn legend(&self) -> String {
        if self.unit.is_empty() {
            self.name.clone()
        } else {
            format!("{}（{}）", self.name, self.unit)
        }
    }

    /// 命中的映射项。按「最近的码值」匹配，容差 0.5，
    /// 这样 float 算出的 5.9999999 会落到 6 上。
    pub fn find_mapping(&self, value: f64) -> Option<&ValueMapping> {
        if self.value_map.is_empty() || !value.is_finite() {
            return None;
        }
        self.value_map
            .iter()
            .filter(|m| (value - m.value).abs() < MAPPING_TOLERANCE)
            .min_by(|a, b| {
                (a.value - value)
                    .abs()
                    .partial_cmp(&(b.value - value).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    }

    /// 命中映射就显示文字，否则按 decimals 显示数值；无数据显示 `--`。
    pub fn format_value(&self, value: f64) -> String {
        if !value.is_finite() {
            return "--".to_string();
        }
        if let Some(m) = self.find_mapping(value) {
            if !m.text.is_empty() {
                return m.text.clone();
            }
        }
        format!("{:.*}", self.decimals as usize, value)
    }

    /// 状态卡用的带单位文本。文字状态不拼单位——「故障 %」没有意义。
    pub fn format_with_unit(&self, value: f64) -> String {
        if !value.is_finite() {
            return "--".to_string();
        }
        if self.find_mapping(value).is_some() {
            return self.format_value(value);
        }
        let text = self.format_value(value);
        if self.unit.is_empty() {
            text
        } else {
            format!("{text} {}", self.unit)
        }
    }

    /// 命中映射时返回其颜色字符串，否则空。
    pub fn mapped_color_name(&self, value: f64) -> String {
        self.find_mapping(value)
            .map(|m| m.color.clone())
            .unwrap_or_default()
    }

    /// 采集下拉框里的完整描述。
    pub fn describe_source(&self) -> String {
        match self.source {
            SignalSource::CanopenTpdo => format!(
                "节点 0x{:02X} · TPDO{} · {} · 位偏移 {}",
                self.address.node,
                self.address.pdo + 1,
                self.address.text(),
                self.address.offset
            ),
            SignalSource::CanopenSdo => {
                format!(
                    "节点 0x{:02X} · SDO {}",
                    self.address.node,
                    self.address.text()
                )
            }
            other => source_name(other).to_string(),
        }
    }
}

pub fn source_name(source: SignalSource) -> &'static str {
    match source {
        SignalSource::CanopenTpdo => "CANopen TPDO",
        SignalSource::CanopenSdo => "CANopen SDO",
        SignalSource::Derived => "派生信号",
        SignalSource::None => "手工通道",
    }
}

/// 一张图：标题 + 若干曲线 + Y 轴策略。多张图纵向排列，按 weight 分配高度。
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct ChartDefinition {
    pub id: String,
    #[serde(default)]
    pub title: String,
    /// 曲线顺序即图例顺序
    #[serde(default)]
    pub signal_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub auto_y: bool,
    #[serde(default)]
    pub y_min: f64,
    #[serde(default = "default_one")]
    pub y_max: f64,
    #[serde(default = "default_one_u32")]
    pub weight: u32,
    #[serde(default = "default_true")]
    pub visible: bool,
}

fn default_one() -> f64 {
    1.0
}
fn default_one_u32() -> u32 {
    1
}

/// 一张状态卡：绑定一个信号，选一种统计方式。
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct StatusCardDefinition {
    pub id: String,
    /// 空则用信号自己的名字
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub signal_id: String,
    #[serde(default)]
    pub aggregate: StatusAggregate,
    #[serde(default = "default_true")]
    pub use_value_map: bool,
    #[serde(default = "default_true")]
    pub show_unit: bool,
}

/// 一个快捷指令按钮。
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase", default)]
pub struct CommandDefinition {
    pub id: String,
    pub label: String,
    pub kind: CommandKind,
    /// 设备指令的固定目标节点。旧配置中的 0 需要重新指定。
    #[serde(with = "hex2")]
    #[ts(type = "string")]
    pub node: u8,
    #[serde(with = "hex4")]
    #[ts(type = "string")]
    pub index: u16,
    pub subindex: u8,
    /// SDO 写入值，按目标类型解析，例如 "150" 或 "0x96"
    pub value_text: String,
    pub pdo_number: u32,
    pub field_values: Vec<String>,
    /// NMT 命令：1 启动 / 2 停止 / 128 预操作 / 129 复位节点 / 130 复位通信
    pub nmt_command: i32,
    pub sync_period_ms: u32,
    pub sync_overflow: u32,
    pub payload: String,
    pub append_newline: bool,
    /// 组合流程中按顺序执行的 CAN 指令 ID。
    pub steps: Vec<String>,
    /// 执行时提示输入目标节点 ID。
    pub prompt_for_node: bool,
    /// SDO 写入时提示输入写入值。
    pub prompt_for_value: bool,
    pub require_confirm: bool,
    pub confirm_text: String,
}

/// 手写 Default，让 `CommandDefinition::default()` 和「JSON 里省略这些字段」
/// 得到同一个结果。struct 级的 `#[serde(default)]` 走的就是这个 impl。
impl Default for CommandDefinition {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            kind: CommandKind::default(),
            node: 0,
            index: 0,
            subindex: 0,
            value_text: String::new(),
            pdo_number: 0,
            field_values: Vec::new(),
            nmt_command: 0,
            sync_period_ms: 100,
            sync_overflow: 0,
            payload: String::new(),
            append_newline: true,
            steps: Vec::new(),
            prompt_for_node: false,
            prompt_for_value: false,
            require_confirm: false,
            confirm_text: String::new(),
        }
    }
}

impl CommandDefinition {
    /// NMT 和组合指令始终要求确认；SDO 写入通信参数区（0x1000–0x1FFF）也算，
    /// 因为改 COB-ID、心跳周期会让整机联网行为变化。
    pub fn is_destructive(&self) -> bool {
        match self.kind {
            CommandKind::Nmt | CommandKind::Sequence => true,
            CommandKind::SdoWrite => self.index >= 0x1000 && self.index < 0x2000,
            _ => false,
        }
    }

    /// **破坏性指令的确认要求不允许被配置文件关掉。**
    /// 工程文件是纯文本谁都能改，但 NMT 复位会让正在跑的机器停下来。
    /// 反序列化后一律调用本方法纠正。
    pub fn enforce_confirm(&mut self) {
        if self.is_destructive() {
            self.require_confirm = true;
        }
    }
}

// ── 工程配置 ──────────────────────────────────────────────────────────────

/// 模板对设备库的引用：只写设备和节点，不复制 EDS 内容。
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase", default)]
pub struct DeviceRef {
    #[serde(with = "hex2")]
    #[ts(type = "string")]
    pub node: u8,
    /// 设备库里的设备 ID。
    pub device: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default, TS)]
#[ts(export, export_to = "../../../web/src/bindings/")]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectConfig {
    pub format: u32,
    pub name: String,
    /// 应用模板时同步到设备库的节点绑定。
    #[serde(default)]
    pub devices: Vec<DeviceRef>,
    pub signals: Vec<SignalDefinition>,
    pub charts: Vec<ChartDefinition>,
    pub cards: Vec<StatusCardDefinition>,
    pub commands: Vec<CommandDefinition>,
}

impl ProjectConfig {
    pub fn from_json(text: &str) -> Result<Self, String> {
        let mut config: Self =
            serde_json::from_str(text).map_err(|e| format!("JSON 解析失败：{e}"))?;
        config.finish_load()?;
        Ok(config)
    }

    pub fn from_value(value: serde_json::Value) -> Result<Self, String> {
        let mut config: Self =
            serde_json::from_value(value).map_err(|e| format!("JSON 结构不符：{e}"))?;
        config.finish_load()?;
        Ok(config)
    }

    /// 加载后的统一处理：版本检查、强制确认位、清理悬空引用。
    ///
    /// 手工编辑很容易留下悬空引用，这里选择**清理而不是拒绝打开**，
    /// 保证打开工程后界面自洽；但版本不对必须拒绝，否则会把新格式当旧格式误读。
    fn finish_load(&mut self) -> Result<(), String> {
        if self.format == 0 || self.format > CURRENT_FORMAT {
            return Err(format!(
                "配置格式版本 {} 不受支持（当前 {}）",
                self.format, CURRENT_FORMAT
            ));
        }
        for command in &mut self.commands {
            command.enforce_confirm();
        }
        // id 为空时用位置生成一个，避免后面引用不到。
        for (i, signal) in self.signals.iter_mut().enumerate() {
            if signal.id.is_empty() {
                signal.id = format!("sig-{}", i + 1);
            }
            if signal.name.is_empty() {
                signal.name = signal.id.clone();
            }
            if !signal.scale.is_finite() {
                signal.scale = 1.0;
            }
            if !signal.bias.is_finite() {
                signal.bias = 0.0;
            }
        }
        self.prune();
        self.validate()
    }

    pub fn to_json_pretty(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| format!("序列化失败：{e}"))
    }

    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
        Self::from_json(&text)
    }

    pub fn save(&self, path: &std::path::Path) -> Result<(), String> {
        self.validate()?;
        // 先写临时文件再 rename，避免写一半掉电留下损坏的工程文件。
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, self.to_json_pretty()?)
            .map_err(|e| format!("写入 {} 失败：{e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("替换 {} 失败：{e}", path.display()))
    }

    // ---- 查询 ----

    pub fn signal(&self, id: &str) -> Option<&SignalDefinition> {
        self.signals.iter().find(|s| s.id == id)
    }

    pub fn signal_mut(&mut self, id: &str) -> Option<&mut SignalDefinition> {
        self.signals.iter_mut().find(|s| s.id == id)
    }

    /// 参与归档的信号，顺序即会话文件的列顺序。
    pub fn recorded_signals(&self) -> Vec<&SignalDefinition> {
        self.signals.iter().filter(|s| s.recorded).collect()
    }

    /// 信号在归档里的列号；未参与归档返回 None。
    pub fn archive_channel(&self, signal_id: &str) -> Option<usize> {
        self.recorded_signals()
            .iter()
            .position(|s| s.id == signal_id)
    }

    /// 导出用的列名。
    pub fn archive_keys(&self) -> Vec<String> {
        self.recorded_signals()
            .iter()
            .map(|s| {
                if s.key.is_empty() {
                    s.id.clone()
                } else {
                    s.key.clone()
                }
            })
            .collect()
    }

    pub fn create_id(&self, prefix: &str) -> String {
        let mut next = 1u32;
        let mut bump = |id: &str| {
            if let Some(rest) = id.strip_prefix(&format!("{prefix}-")) {
                if let Ok(n) = rest.parse::<u32>() {
                    next = next.max(n + 1);
                }
            }
        };
        for s in &self.signals {
            bump(&s.id);
        }
        for c in &self.charts {
            bump(&c.id);
        }
        for c in &self.cards {
            bump(&c.id);
        }
        for c in &self.commands {
            bump(&c.id);
        }
        format!("{prefix}-{next}")
    }

    // ---- 增删 ----

    /// 追加信号并返回其 id。id 为空或与现有冲突时自动生成。
    pub fn add_signal(&mut self, mut signal: SignalDefinition) -> String {
        if signal.id.is_empty() || self.signal(&signal.id).is_some() {
            signal.id = self.create_id("sig");
        }
        if signal.name.is_empty() {
            signal.name = signal.id.clone();
        }
        let id = signal.id.clone();
        self.signals.push(signal);
        id
    }

    /// 删除信号，同时清掉图表曲线和状态卡里的引用。被派生信号引用时返回 false。
    pub fn remove_signal(&mut self, id: &str) -> bool {
        if self.signals.iter().any(|signal| {
            signal.source == SignalSource::Derived
                && signal
                    .derived
                    .as_ref()
                    .is_some_and(|derived| derived.uses(id))
        }) {
            return false;
        }
        let before = self.signals.len();
        self.signals.retain(|s| s.id != id);
        if self.signals.len() == before {
            return false;
        }
        for chart in &mut self.charts {
            chart.signal_ids.retain(|s| s != id);
        }
        self.cards.retain(|c| c.signal_id != id);
        true
    }

    // ---- 校验与清理 ----

    /// 校验配置自洽性。手工编辑过的文件在保存前必须过这一关。
    pub fn validate(&self) -> Result<(), String> {
        for command in &self.commands {
            if command.node > 127 {
                return Err(format!("指令 {} 的节点 ID 必须在 0–127 之间", command.id));
            }
            if command.kind == CommandKind::Sequence {
                if !(2..=32).contains(&command.steps.len()) {
                    return Err(format!("组合指令 {} 需要 2–32 个步骤", command.label));
                }
                let mut step_ids = std::collections::HashSet::new();
                for step_id in &command.steps {
                    if !step_ids.insert(step_id) {
                        return Err(format!("组合指令 {} 不能重复包含同一条指令", command.label));
                    }
                    let mut matches = self.commands.iter().filter(|item| item.id == *step_id);
                    let step = matches.next().ok_or_else(|| {
                        format!("组合指令 {} 引用了不存在的指令 {step_id}", command.label)
                    })?;
                    if matches.next().is_some() {
                        return Err(format!(
                            "组合指令 {} 引用了重复 ID {step_id}",
                            command.label
                        ));
                    }
                    if matches!(
                        step.kind,
                        CommandKind::Sequence | CommandKind::UartText | CommandKind::UartHex
                    ) {
                        return Err(format!("组合指令 {} 只能包含单条 CAN 指令", command.label));
                    }
                    if step.prompt_for_node || step.prompt_for_value {
                        return Err(format!(
                            "组合指令 {} 不能包含需要运行时输入参数的指令",
                            command.label
                        ));
                    }
                }
            }
            if command.prompt_for_node
                && !matches!(
                    command.kind,
                    CommandKind::SdoRead
                        | CommandKind::SdoWrite
                        | CommandKind::Nmt
                        | CommandKind::RpdoSend
                )
            {
                return Err(format!("指令 {} 不支持运行时输入节点 ID", command.label));
            }
            if command.prompt_for_value && command.kind != CommandKind::SdoWrite {
                return Err(format!("指令 {} 不支持运行时输入写入值", command.label));
            }
        }
        for device in &self.devices {
            if !(1..=127).contains(&device.node) {
                return Err(format!(
                    "设备 {} 的节点 ID 必须在 1–127 之间",
                    device.device
                ));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for signal in &self.signals {
            if signal.id.is_empty() {
                return Err("存在没有 id 的信号".to_string());
            }
            if !seen.insert(signal.id.clone()) {
                return Err(format!("信号 id 重复：{}", signal.id));
            }
            if signal.source.is_canopen() && !signal.address.is_valid() {
                return Err(format!(
                    "信号 {} 的来源是 CANopen，但对象地址无效",
                    signal.name
                ));
            }
            if signal.source == SignalSource::Derived {
                self.validate_derived(signal)?;
            } else if signal.derived.is_some() {
                return Err(format!("信号 {} 的来源需要设为派生信号", signal.name));
            }
        }
        // 未归档的信号没有通道号，采集回调送不到它，曲线会永远空白。
        // 这种配置宁可加载/保存时就报错，也不要静默显示 "--"。
        let check = |owner: String, id: &str| -> Result<(), String> {
            let signal = self
                .signal(id)
                .ok_or_else(|| format!("{owner} 引用了不存在的信号 {id}"))?;
            if !signal.recorded {
                return Err(format!("{owner} 引用的信号 {} 未开启归档", signal.name));
            }
            Ok(())
        };
        for chart in &self.charts {
            for id in &chart.signal_ids {
                check(format!("图表 {}", chart.title), id)?;
            }
        }
        for card in &self.cards {
            if !card.signal_id.is_empty() {
                check(format!("状态卡 {}", card.title), &card.signal_id)?;
            }
        }
        Ok(())
    }

    fn validate_derived(&self, signal: &SignalDefinition) -> Result<(), String> {
        let derived = signal
            .derived
            .as_ref()
            .ok_or_else(|| format!("派生信号 {} 缺少运算配置", signal.name))?;
        let left_id = derived.left.signal_id();
        let right_id = derived.right.signal_id();
        if left_id.is_none() && right_id.is_none() {
            return Err(format!("派生信号 {} 至少需要一路 TPDO 信号", signal.name));
        }
        if left_id == right_id {
            return Err(format!("派生信号 {} 需要选择两路不同的信号", signal.name));
        }
        let input_unit = |operand: &'_ DerivedOperand| -> Result<String, String> {
            match operand {
                DerivedOperand::Signal(id) => self
                    .signal(id)
                    .filter(|input| input.source == SignalSource::CanopenTpdo)
                    .map(|input| input.unit.trim().to_owned())
                    .ok_or_else(|| {
                        format!(
                            "派生信号 {} 的输入 {id} 必须是已配置的 TPDO 信号",
                            signal.name
                        )
                    }),
                DerivedOperand::Constant { value, unit } if value.is_finite() => {
                    Ok(unit.trim().to_owned())
                }
                DerivedOperand::Constant { .. } => {
                    Err(format!("派生信号 {} 需要填写有限的常数", signal.name))
                }
            }
        };
        let left = input_unit(&derived.left)?;
        let right = input_unit(&derived.right)?;
        let implicit_constant_unit =
            left_id.is_none() && left.is_empty() || right_id.is_none() && right.is_empty();
        if derived.operation.requires_matching_units() && left != right && !implicit_constant_unit {
            return Err(format!(
                "派生信号 {} 的加法、减法和绝对差须使用相同单位",
                signal.name
            ));
        }
        Ok(())
    }

    /// 丢掉指向不存在或未归档信号的曲线/卡片，返回清理条数。
    pub fn prune(&mut self) -> usize {
        let usable: std::collections::HashSet<&str> = self
            .signals
            .iter()
            .filter(|s| s.recorded)
            .map(|s| s.id.as_str())
            .collect();
        let mut removed = 0;
        for chart in &mut self.charts {
            let before = chart.signal_ids.len();
            chart.signal_ids.retain(|id| usable.contains(id.as_str()));
            removed += before - chart.signal_ids.len();
        }
        let before = self.cards.len();
        self.cards
            .retain(|c| c.signal_id.is_empty() || usable.contains(c.signal_id.as_str()));
        removed += before - self.cards.len();
        removed
    }
}

// ── 十六进制 serde：写出来给人看，读进来宽容 ──────────────────────────────

macro_rules! hex_serde_module {
    ($name:ident, $ty:ty, $digits:expr) => {
        mod $name {
            use super::heximpl;
            use serde::{Deserializer, Serializer};

            pub fn serialize<S: Serializer>(value: &$ty, s: S) -> Result<S::Ok, S::Error> {
                heximpl::serialize_with(u32::from(*value), $digits, s)
            }

            pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<$ty, D::Error> {
                heximpl::deserialize(d)
            }
        }
    };
}

hex_serde_module!(hex2, u8, 2);
hex_serde_module!(hex4, u16, 4);

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal() -> ProjectConfig {
        ProjectConfig {
            format: CURRENT_FORMAT,
            name: "测试工程".into(),
            devices: Vec::new(),
            signals: vec![SignalDefinition {
                id: "sig-1".into(),
                name: "含杂率".into(),
                unit: "%".into(),
                key: "impurity_rate".into(),
                source: SignalSource::CanopenTpdo,
                derived: None,
                address: SignalAddress {
                    node: 5,
                    pdo: 0,
                    index: 0x2000,
                    subindex: 0,
                    offset: 0,
                    bits: 32,
                },
                data_type: 0x0008,
                scale: 100.0,
                bias: 0.0,
                decimals: 2,
                color: String::new(),
                visible: true,
                recorded: true,
                value_map: vec![
                    ValueMapping {
                        value: 0.0,
                        text: "待机".into(),
                        color: String::new(),
                    },
                    ValueMapping {
                        value: 6.0,
                        text: "故障".into(),
                        color: "#E5484D".into(),
                    },
                ],
            }],
            charts: vec![ChartDefinition {
                id: "chart-1".into(),
                title: "品质".into(),
                signal_ids: vec!["sig-1".into()],
                auto_y: false,
                y_min: 0.0,
                y_max: 20.0,
                weight: 1,
                visible: true,
            }],
            cards: vec![StatusCardDefinition {
                id: "card-1".into(),
                title: String::new(),
                signal_id: "sig-1".into(),
                aggregate: StatusAggregate::Average,
                use_value_map: true,
                show_unit: true,
            }],
            commands: vec![CommandDefinition {
                id: "cmd-1".into(),
                label: "读设备类型".into(),
                kind: CommandKind::SdoRead,
                index: 0x1000,
                ..Default::default()
            }],
        }
    }

    #[test]
    fn json_uses_hex_for_canopen_numbers() {
        let text = minimal().to_json_pretty().unwrap();
        assert!(text.contains("\"index\": \"0x2000\""), "{text}");
        assert!(text.contains("\"dataType\": \"0x0008\""), "{text}");
        assert!(text.contains("\"signals\""), "JSON 键名必须是 signals");
    }

    #[test]
    fn accepts_hex_string_and_plain_number() {
        // 配置文件要给人手改，"0x2000"、"2000"、8192 都得能读。
        for form in ["\"0x2000\"", "\"2000\"", "8192"] {
            let json = format!(
                r#"{{"format":1,"signals":[{{"id":"s","source":"canopenTpdo",
                    "address":{{"index":{form},"bits":32}}}}]}}"#
            );
            let config = ProjectConfig::from_json(&json).unwrap();
            assert_eq!(config.signals[0].address.index, 0x2000, "form = {form}");
        }
    }

    #[test]
    fn rejects_out_of_range_canopen_addresses_without_wrapping() {
        for (node, index) in [
            (r#""0x110""#, "8192"),
            ("272", "8192"),
            ("4294967312", "8192"),
            ("-1", "8192"),
            ("128", "8192"),
            ("127", r#""0x12000""#),
            ("127", "73728"),
            ("127", "-1"),
        ] {
            let json = format!(
                r#"{{"format":1,"commands":[{{"id":"write","kind":"sdoWrite","node":{node},"index":{index}}}]}}"#
            );
            assert!(ProjectConfig::from_json(&json).is_err(), "{json}");
        }
    }

    #[test]
    fn round_trip_preserves_everything() {
        let original = minimal();
        let text = original.to_json_pretty().unwrap();
        let restored = ProjectConfig::from_json(&text).unwrap();
        assert_eq!(restored, original);
    }

    #[test]
    fn defaults_fill_in_omitted_fields() {
        let json = r#"{"format":1,"signals":[{"id":"s","name":"转速"}]}"#;
        let config = ProjectConfig::from_json(json).unwrap();
        let s = &config.signals[0];
        assert_eq!(s.scale, 1.0);
        assert_eq!(s.decimals, 2);
        assert!(s.visible && s.recorded);
        assert_eq!(s.source, SignalSource::None);
        assert_eq!(s.address.pdo, -1, "pdo 缺省应是 -1 而不是 0");
    }

    #[test]
    fn destructive_command_cannot_disable_confirm() {
        // 配置文件显式写 false 也必须被强制打开。
        let json = r#"{"format":1,"commands":[
            {"id":"a","label":"复位节点","kind":"nmt","nmtCommand":129,"requireConfirm":false},
            {"id":"b","label":"改 PDO 参数","kind":"sdoWrite","index":"0x1800","subindex":1},
            {"id":"c","label":"读设备类型","kind":"sdoRead","index":"0x1000"}]}"#;
        let config = ProjectConfig::from_json(json).unwrap();
        assert!(config.commands[0].require_confirm, "NMT 必须确认");
        assert!(config.commands[1].require_confirm, "通信参数区写入必须确认");
        assert!(!config.commands[2].require_confirm, "只读 SDO 不需要");
    }

    #[test]
    fn sequence_requires_confirmation_and_round_trips_ordered_steps() {
        let json = r#"{"format":1,"commands":[
            {"id":"read","label":"读状态字","kind":"sdoRead","node":"0x01","index":"0x6041"},
            {"id":"start","label":"启动节点","kind":"nmt","node":"0x01","nmtCommand":1},
            {"id":"startup","label":"启动流程","kind":"sequence","steps":["read","start"],"requireConfirm":false}
        ]}"#;
        let config = ProjectConfig::from_json(json).unwrap();
        let sequence = &config.commands[2];
        assert!(sequence.require_confirm);
        assert_eq!(sequence.steps, ["read", "start"]);
        assert_eq!(
            ProjectConfig::from_json(&config.to_json_pretty().unwrap()).unwrap(),
            config
        );
    }

    #[test]
    fn rejects_invalid_sequence_steps() {
        for commands in [
            r#"[{"id":"flow","kind":"sequence","steps":["missing","missing"]}]"#,
            r#"[{"id":"a","kind":"sdoRead"},{"id":"flow","kind":"sequence","steps":["a","missing"]}]"#,
            r#"[{"id":"a","kind":"uartText"},{"id":"flow","kind":"sequence","steps":["a","a"]}]"#,
            r#"[{"id":"a","kind":"sdoRead"},{"id":"flow","kind":"sequence","steps":["a","a"]}]"#,
        ] {
            let json = format!(r#"{{"format":1,"commands":{commands}}}"#);
            assert!(ProjectConfig::from_json(&json).is_err(), "{json}");
        }
    }

    #[test]
    fn validates_runtime_parameter_kinds_and_sequence_compatibility() {
        let config = ProjectConfig::from_json(
            r#"{"format":1,"commands":[
                {"id":"speed","kind":"sdoWrite","promptForNode":true,"promptForValue":true}
            ]}"#,
        )
        .unwrap();
        let speed = &config.commands[0];
        assert!(speed.prompt_for_node && speed.prompt_for_value);
        assert_eq!(speed.node, 0, "节点由执行时输入");
        let persisted = ProjectConfig::from_json(&config.to_json_pretty().unwrap()).unwrap();
        assert!(persisted.commands[0].prompt_for_node && persisted.commands[0].prompt_for_value);

        for commands in [
            r#"[{"id":"uart","kind":"uartText","promptForNode":true}]"#,
            r#"[{"id":"read","kind":"sdoRead","promptForValue":true}]"#,
            r#"[{"id":"speed","kind":"sdoWrite","promptForValue":true},{"id":"flow","kind":"sequence","steps":["speed","speed-2"]},{"id":"speed-2","kind":"sdoRead"}]"#,
        ] {
            let json = format!(r#"{{"format":1,"commands":{commands}}}"#);
            assert!(ProjectConfig::from_json(&json).is_err(), "{json}");
        }
    }

    #[test]
    fn rejects_unsupported_format_version() {
        let json = format!(r#"{{"format":{}}}"#, CURRENT_FORMAT + 1);
        let err = ProjectConfig::from_json(&json).unwrap_err();
        assert!(err.contains("不受支持"), "{err}");
    }

    #[test]
    fn derived_inputs_must_exist_be_distinct_and_have_compatible_units() {
        let json = r#"{
            "format":1,
            "signals":[
                {"id":"left", "unit":"rpm", "source":"canopenTpdo", "address":{"index":"0x2000","bits":16}},
                {"id":"right", "unit":"rpm", "source":"canopenTpdo", "address":{"index":"0x2001","bits":16}},
                {"id":"difference", "source":"derived", "derived":{"leftSignalId":"left","rightSignalId":"right","operation":"subtract"}}
            ]
        }"#;
        let mut config = ProjectConfig::from_json(json).unwrap();
        assert_eq!(config.signals[2].derived.as_ref().unwrap().max_skew_ms, 100);
        assert!(!config.remove_signal("right"));
        assert_eq!(
            ProjectConfig::from_json(&config.to_json_pretty().unwrap()).unwrap(),
            config
        );

        config.signals[1].unit = "Nm".into();
        for operation in [
            DerivedOperation::Add,
            DerivedOperation::Subtract,
            DerivedOperation::AbsoluteDifference,
        ] {
            config.signals[2].derived.as_mut().unwrap().operation = operation;
            assert!(config.validate().unwrap_err().contains("相同单位"));
        }
        for operation in [DerivedOperation::Multiply, DerivedOperation::Divide] {
            config.signals[2].derived.as_mut().unwrap().operation = operation;
            assert!(config.validate().is_ok());
        }
        config.signals[2].derived.as_mut().unwrap().right = DerivedOperand::Signal("left".into());
        assert!(config.validate().unwrap_err().contains("两路不同"));
        for invalid in ["missing", "difference"] {
            config.signals[2].derived.as_mut().unwrap().right =
                DerivedOperand::Signal(invalid.into());
            assert!(config.validate().unwrap_err().contains("已配置的 TPDO"));
        }
    }

    #[test]
    fn prune_drops_references_to_unrecorded_signals() {
        let mut config = minimal();
        config.signals[0].recorded = false;
        // 图表和卡片都引用了 sig-1，关闭归档后两者都该被摘掉。
        assert_eq!(config.prune(), 2);
        assert!(config.charts[0].signal_ids.is_empty());
        assert!(config.cards.is_empty());
        config.validate().unwrap();
    }

    #[test]
    fn validate_rejects_unrecorded_reference_and_duplicate_id() {
        let mut config = minimal();
        config.signals[0].recorded = false;
        let err = config.validate().unwrap_err();
        assert!(err.contains("未开启归档"), "{err}");

        let mut config = minimal();
        let dup = config.signals[0].clone();
        config.signals.push(dup);
        let err = config.validate().unwrap_err();
        assert!(err.contains("重复"), "{err}");

        let mut config = minimal();
        config.signals[0].address.index = 0; // CANopen 来源但地址无效
        let err = config.validate().unwrap_err();
        assert!(err.contains("地址无效"), "{err}");
    }

    #[test]
    fn archive_order_follows_recorded_signals() {
        let mut config = minimal();
        let id2 = config.add_signal(SignalDefinition {
            id: String::new(),
            name: "转速".into(),
            key: "motor_speed".into(),
            ..Default::default()
        });
        assert_eq!(config.archive_keys(), vec!["impurity_rate", "motor_speed"]);
        assert_eq!(config.archive_channel("sig-1"), Some(0));
        assert_eq!(config.archive_channel(&id2), Some(1));

        // 关掉第一路的归档，后面的列号必须整体前移。
        config.signal_mut("sig-1").unwrap().recorded = false;
        config.charts[0].signal_ids.clear();
        config.cards.clear();
        assert_eq!(config.archive_keys(), vec!["motor_speed"]);
        assert_eq!(config.archive_channel("sig-1"), None);
        assert_eq!(config.archive_channel(&id2), Some(0));
    }

    #[test]
    fn remove_signal_cascades_to_charts_and_cards() {
        let mut config = minimal();
        assert!(config.remove_signal("sig-1"));
        assert!(config.charts[0].signal_ids.is_empty());
        assert!(config.cards.is_empty());
        config.validate().unwrap();
        assert!(!config.remove_signal("sig-1"));
    }

    #[test]
    fn value_map_formats_status_text() {
        let s = &minimal().signals[0];
        assert_eq!(s.format_value(0.0), "待机");
        assert_eq!(s.format_value(6.0), "故障");
        assert_eq!(s.mapped_color_name(6.0), "#E5484D");
        assert!(s.mapped_color_name(0.0).is_empty());
        // float 误差要落到最近的码值
        assert_eq!(s.format_value(5.9999999), "故障");
        assert_eq!(s.format_value(2.5), "2.50");
        assert_eq!(s.format_with_unit(2.5), "2.50 %");
        assert_eq!(s.format_with_unit(6.0), "故障", "文字状态不拼单位");
        assert_eq!(s.format_value(f64::NAN), "--");
        assert_eq!(s.legend(), "含杂率（%）");
    }

    #[test]
    fn scale_round_trips_and_never_divides_by_zero() {
        let s = minimal().signals[0].clone();
        assert!((s.apply_scale(0.021) - 2.1).abs() < 1e-9);
        assert!((s.remove_scale(2.1) - 0.021).abs() < 1e-9);

        let mut zero = s.clone();
        zero.scale = 0.0;
        assert_eq!(zero.remove_scale(123.0), 0.0);
        assert!(zero.remove_scale(123.0).is_finite());
    }

    #[test]
    fn create_id_is_unique() {
        let mut config = minimal();
        assert_eq!(config.create_id("cmd"), "cmd-2"); // 已有 cmd-1
        assert_eq!(config.create_id("chart"), "chart-2");
        let id = config.add_signal(SignalDefinition {
            name: "新信号".into(),
            ..Default::default()
        });
        assert_eq!(id, "sig-2");
        // 撞上已有 id 时必须换新 id，不能覆盖原信号。
        let clash = config.add_signal(SignalDefinition {
            id: id.clone(),
            name: "撞名".into(),
            ..Default::default()
        });
        assert_ne!(clash, id);
        assert_eq!(config.signal(&id).unwrap().name, "新信号");
        assert_eq!(config.signal(&clash).unwrap().name, "撞名");
    }

    #[test]
    fn address_text_formatting() {
        let a = minimal().signals[0].address;
        assert_eq!(a.text(), "0x2000:00");
        assert!(!SignalAddress::default().is_valid());
        assert_eq!(SignalAddress::default().text(), "—");
    }

    #[test]
    fn describe_source_mentions_node_and_offset() {
        let s = &minimal().signals[0];
        let text = s.describe_source();
        assert!(text.contains("0x05"), "{text}");
        assert!(text.contains("TPDO1"), "{text}");
        assert!(text.contains("0x2000:00"), "{text}");
    }
}
