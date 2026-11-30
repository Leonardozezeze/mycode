//! station-protocol：上下位机共享的 CANopen 数据模型。
//!
//! 这个 crate 是**契约层**：
//! - 上位机（station-core）用它解码 TPDO、读写工程配置；
//! - 前端通过 ts-rs 生成对应的 TypeScript 类型，不手写；
//! - 将来下位机（embassy 固件）也可以直接依赖它，
//!   这样对象字典和信号语义在两侧是同一份代码，不可能漂移。
//!
//! 因此本 crate 保持 `no_std` 友好的姿态：不依赖 tokio、不依赖 axum、不做 IO
//! （工程配置的读写放在 `config` 模块里用 std，将来可拆 feature）。

//! # 与 CANopen 库的分工
//!
//! 协议语义走 [`canopen_rs`]（sans-I/O 纯状态机，不碰 socket，与固件共用同一份实现）：
//! CiA 301 数据类型、`Value` 编解码、SDO/NMT/SYNC/EMCY 状态机。
//!
//! 本 crate 只负责两件 `canopen-rs` 不管的事：
//! - [`codec`]：PDO 载荷的位提取（跨字节、非对齐）
//! - [`config`]：工作台配置——信号绑定、图表、状态卡、快捷指令。
//!   这是应用层 schema，不属于 CANopen 协议本身。
//!
//! **不引入 `canopen-host`**：它的 `transport`/`async_transport` 绑死 socketcan 3.x，
//! 会和 station-core 用的 socketcan 4.0 撞出两个大版本；而它的 EDS 解析与
//! build.rs 代码生成是"编译期固定 OD"路线，和我们要的"运行时从 JSON 读配置"相反。
//! 将来真需要 EDS 导入时再单独评估。
//!
//! 注意 `canopen-rs` 的对象字典是 heapless + const 泛型（为固件设计），
//! 上位机的信号表要运行时任意增删，所以配置模型用自己的 `Vec`，不套它的 OD。

pub mod codec;
pub mod config;
pub mod wire;

pub use codec::{decode_field, extract_field, pack_fields, value_to_f64, DataType, Value};
pub use config::{
    ChartDefinition, CommandDefinition, CommandKind, DerivedOperand, DerivedOperation,
    DerivedSignal, DeviceRef, ProjectConfig, SignalAddress, SignalDefinition, SignalSource,
    StatusAggregate, StatusCardDefinition, ValueMapping, CURRENT_FORMAT,
};
pub use wire::{Batch, Hello, RecordingStatus, SignalMeta, Stats};

// ── CANopen 数值的 JSON 表示 ────────────────────────────────────────────────
// 配置文件是要给人手改的，所以 index / subindex / node / dataType 一律写成
// 0x 前缀的十六进制字符串；反序列化时同时接受字符串和数字。
// 不带前缀时按十六进制理解（CANopen 习惯）。

pub(crate) mod heximpl {
    use serde::de::{self, Visitor};
    use serde::{Deserializer, Serializer};
    use std::fmt;

    pub fn parse(text: &str) -> Option<u32> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        let digits = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            .unwrap_or(trimmed);
        u32::from_str_radix(digits, 16).ok()
    }

    pub fn serialize_with<S, T>(value: T, digits: usize, s: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: Into<u32>,
    {
        s.serialize_str(&format!("0x{:0width$X}", value.into(), width = digits))
    }

    struct HexVisitor<T>(std::marker::PhantomData<T>);

    impl<'de, T> Visitor<'de> for HexVisitor<T>
    where
        T: TryFrom<u32>,
        <T as TryFrom<u32>>::Error: fmt::Display,
    {
        type Value = T;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("十六进制字符串（如 \"0x2000\"）或数字")
        }

        fn visit_str<E: de::Error>(self, v: &str) -> Result<T, E> {
            parse(v)
                .and_then(|n| T::try_from(n).ok())
                .ok_or_else(|| E::custom(format!("无法解析为 CANopen 数值：{v}")))
        }

        fn visit_u64<E: de::Error>(self, v: u64) -> Result<T, E> {
            let value = u32::try_from(v).map_err(E::custom)?;
            T::try_from(value).map_err(E::custom)
        }

        fn visit_i64<E: de::Error>(self, v: i64) -> Result<T, E> {
            self.visit_u64(u64::try_from(v).map_err(E::custom)?)
        }
    }

    pub fn deserialize<'de, D, T>(d: D) -> Result<T, D::Error>
    where
        D: Deserializer<'de>,
        T: TryFrom<u32>,
        <T as TryFrom<u32>>::Error: fmt::Display,
    {
        d.deserialize_any(HexVisitor(std::marker::PhantomData))
    }
}

/// 生成一个固定位宽的十六进制 serde 模块，供 `#[serde(with = "...")]` 使用。
macro_rules! hex_module {
    ($name:ident, $digits:expr) => {
        pub mod $name {
            use super::heximpl;
            use serde::{Deserializer, Serializer};

            pub fn serialize<S, T>(value: &T, s: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
                T: Copy + Into<u32>,
            {
                heximpl::serialize_with(*value, $digits, s)
            }

            pub fn deserialize<'de, D, T>(d: D) -> Result<T, D::Error>
            where
                D: Deserializer<'de>,
                T: TryFrom<u32>,
                <T as TryFrom<u32>>::Error: std::fmt::Display,
            {
                heximpl::deserialize(d)
            }
        }
    };
}

hex_module!(hex2, 2);
hex_module!(hex4, 4);

pub mod archive;
