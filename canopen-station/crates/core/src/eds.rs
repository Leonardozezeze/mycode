//! EDS 解析：只取控制台需要的部分——设备身份和可操作对象。
//!
//! EDS 是文本 ini 风格：`[HHHH]` / `[HHHHsubXX]` 段，`[DeviceInfo]` 描述厂商/产品。
//! 解析放在后端，前端不再自己读 EDS，HTTP 客户端看到的是同一份对象字典。

use std::collections::BTreeMap;

use serde::Serialize;

/// EDS 文件大小上限，和旧前端保持一致。
pub const MAX_EDS_BYTES: usize = 4 * 1024 * 1024;

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct EdsDeviceInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u32>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct EdsEntry {
    pub index: u16,
    pub subindex: u8,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_type: Option<u16>,
    pub access: String,
}

#[derive(Clone, Debug, Default)]
pub struct ParsedEds {
    pub device: EdsDeviceInfo,
    pub entries: Vec<EdsEntry>,
}

/// EDS 常见 Windows-1252。优先按 UTF-8，失败时按单字节 Latin-1 解，至少不丢结构。
pub fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().map(|byte| *byte as char).collect(),
    }
}

fn clean(value: &str) -> &str {
    value
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches('"')
        .trim()
}

fn number(text: &str) -> Option<u32> {
    let text = clean(text);
    if text.is_empty() {
        return None;
    }
    if let Some(rest) = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .or_else(|| text.strip_prefix('$'))
    {
        return u32::from_str_radix(rest, 16).ok();
    }
    text.parse().ok()
}

fn parse_section(header: &str) -> Option<(u16, u8)> {
    let header = header.trim().to_ascii_lowercase();
    let (index, subindex) = match header.split_once("sub") {
        Some((index, sub)) => (index, sub),
        None => (header.as_str(), "0"),
    };
    if index.is_empty() || index.len() > 4 || subindex.is_empty() || subindex.len() > 2 {
        return None;
    }
    let index = u16::from_str_radix(index, 16).ok()?;
    let subindex = u8::from_str_radix(subindex, 16).ok()?;
    Some((index, subindex))
}

enum Current {
    None,
    Device,
    Object(u16, u8),
}

pub fn parse(text: &str) -> Result<ParsedEds, String> {
    let mut sections: BTreeMap<(u16, u8), BTreeMap<String, String>> = BTreeMap::new();
    let mut device_info: BTreeMap<String, String> = BTreeMap::new();
    let mut current = Current::None;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            let Some(end) = line.find(']') else {
                current = Current::None;
                continue;
            };
            let header = &line[1..end];
            if header.trim().eq_ignore_ascii_case("deviceinfo") {
                current = Current::Device;
            } else {
                current = match parse_section(header) {
                    Some((index, subindex)) => Current::Object(index, subindex),
                    None => Current::None,
                };
            }
            continue;
        }
        let Some(equals) = line.find('=') else {
            continue;
        };
        let key = line[..equals].trim().to_ascii_lowercase();
        let value = line[equals + 1..].trim().to_owned();
        match current {
            Current::None => {}
            Current::Device => {
                device_info.insert(key, value);
            }
            Current::Object(index, subindex) => {
                sections
                    .entry((index, subindex))
                    .or_default()
                    .insert(key, value);
            }
        }
    }

    let device = EdsDeviceInfo {
        vendor_name: device_info
            .get("vendorname")
            .map(|value| clean(value).to_owned())
            .filter(|value| !value.is_empty()),
        product_name: device_info
            .get("productname")
            .map(|value| clean(value).to_owned())
            .filter(|value| !value.is_empty()),
        vendor_id: device_info
            .get("vendornumber")
            .and_then(|value| number(value)),
        product_id: device_info
            .get("productnumber")
            .and_then(|value| number(value)),
        revision: device_info
            .get("revisionnumber")
            .and_then(|value| number(value)),
    };

    let mut entries = Vec::new();
    for ((index, subindex), properties) in sections {
        let data_type = properties
            .get("datatype")
            .and_then(|value| number(value))
            .and_then(|value| u16::try_from(value).ok())
            .filter(|value| *value > 0);
        let access = properties
            .get("accesstype")
            .map(|value| clean(value).to_ascii_lowercase())
            .unwrap_or_default();
        // 数组/记录的容器段没有类型和访问属性，跳过。
        if data_type.is_none() && access.is_empty() {
            continue;
        }
        let name = properties
            .get("parametername")
            .map(|value| clean(value).to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| format!("对象 0x{index:04X}:{subindex:02X}"));
        entries.push(EdsEntry {
            index,
            subindex,
            name,
            data_type,
            access,
        });
        if entries.len() >= 20_000 {
            return Err("EDS 对象数量过多".into());
        }
    }
    if entries.is_empty() {
        return Err("EDS 中没有可识别的对象或子索引段".into());
    }
    Ok(ParsedEds { device, entries })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_identity_and_skips_containers() {
        let text = "[DeviceInfo]\n\
            VendorName=\"Acme\"\n\
            ProductName = \"Sensor X\"\n\
            VendorNumber=0x123\n\
            ProductNumber=0x456\n\
            RevisionNumber=2\n\
            [1000]\n\
            ParameterName=\"Device type\"\n\
            DataType=0x0007\n\
            AccessType=ro\n\
            [1018]\n\
            ObjectType=0x0009\n\
            [2000sub1]\n\
            ParameterName=\"Value\"\n\
            DataType=8\n\
            AccessType=RW\n";
        let parsed = parse(text).unwrap();
        assert_eq!(parsed.device.vendor_id, Some(0x123));
        assert_eq!(parsed.device.product_id, Some(0x456));
        assert_eq!(parsed.device.product_name.as_deref(), Some("Sensor X"));
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(parsed.entries[0].index, 0x1000);
        assert_eq!(parsed.entries[1].index, 0x2000);
        assert_eq!(parsed.entries[1].subindex, 1);
        assert_eq!(parsed.entries[1].access, "rw");
    }

    #[test]
    fn rejects_eds_without_objects() {
        assert!(parse("[DeviceInfo]\nProductName=\"x\"\n").is_err());
    }
}
