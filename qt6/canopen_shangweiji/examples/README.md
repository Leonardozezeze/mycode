# 工程配置格式

一个 `.json` 文件就是一个上位机工作台：**信号定义 + 图表布局 + 状态卡 + 快捷指令**。
接新项目时不用改代码，照着 `CANopen进料机组-示例.json` 改一份即可。

- `默认工作台-破碎率含杂率.json` — 重构前那套固定界面，由 `ProjectConfig::legacyDefault()` 生成，用作兜底
- `CANopen进料机组-示例.json` — 手写的 CANopen 工程，展示 TPDO 绑定和状态码映射

以 `_` 开头的键会被加载器忽略，可以用来写注释。

## 核心原则：一个信号只配置一次

`signals` 里定义的对象拥有这个名字、单位、换算、颜色、状态码文字。
`charts` / `cards` 只用 `id` 引用它，不重复任何显示属性。
改一处定义，曲线、图例、状态卡、CSV 列名全部同步。

## signals

| 字段 | 说明 |
| --- | --- |
| `id` | 工程内唯一标识，图表和状态卡靠它引用 |
| `name` | 显示名，例如「含杂率」 |
| `unit` | 单位，可为空。命中 `valueMap` 显示文字时不拼单位 |
| `key` | CSV/JSON 导出的列名，建议 ASCII。留空则用 `id` |
| `source` | `canopenTpdo` / `canopenSdo` / `legacySerial` / `legacyCan` / `none` |
| `address` | `{node, pdo, index, subindex, offset, bits}`；`pdo` 是**零基**偏移，TPDO1 写 0 |
| `dataType` | CANopen 类型码：`0x0004` INT32、`0x0005` UINT8、`0x0006` UINT16、`0x0007` UINT32、`0x0008` REAL32、`0x0011` REAL64 |
| `scale` / `bias` | 工程量 = 原始值 × scale + bias。设备上报 0～1 比例时填 100 |
| `decimals` | 显示小数位 |
| `color` | `#RRGGBB`，留空由图表自动分配 |
| `visible` | 是否作为曲线显示（`false` 时仍会归档，可只给状态卡用） |
| `recorded` | 是否写入会话归档，见下方约束 |
| `valueMap` | `[{value, text, color}]`，把状态码显示成文字 |

`index` / `subindex` / `dataType` / `node` 可以写 `"0x2000"`、`"2000"` 或数字 `8192`。
**不带 `0x` 前缀时按十六进制理解**（CANopen 习惯），所以想表达十进制请显式写数字类型。

`valueMap` 按「最近的码值」匹配，容差 0.5，这样 float 换算出的 `5.9999999` 会落到 `6` 上。

## charts

`{id, title, signalIds[], autoY, yMin, yMax, weight, visible}`

`signalIds` 的顺序就是图例顺序。`autoY: false` 时用 `yMin`/`yMax` 固定量程。
`weight` 是纵向占比，多张图按权重分配高度。

## cards

`{id, title, signalId, aggregate, useValueMap, showUnit}`

`aggregate`：`latest`（当前值）/ `average` / `min` / `max` / `delta`（峰峰值）。
`title` 留空时用信号自己的名字。`useValueMap: true` 时命中映射就显示文字而非数字。

## commands

`{id, label, kind, node, ...}`

| kind | 额外字段 |
| --- | --- |
| `sdoRead` | `index`, `subindex` |
| `sdoWrite` | `index`, `subindex`, `valueText` |
| `rpdoSend` | `pdoNumber`, `fieldValues[]` |
| `nmt` | `nmtCommand`：1 启动 / 2 停止 / 128 预操作 / 129 复位节点 / 130 复位通信 |
| `syncOnce` | — |
| `syncStart` | `syncPeriodMs`, `syncOverflow` |
| `syncStop` | — |
| `uartText` | `payload`, `appendNewline` |
| `uartHex` | `payload` |

**安全约束**：NMT 命令、以及写入 `0x1000`–`0x1FFF`（通信参数区）的 SDO，
`requireConfirm` 会被强制置为 `true`，配置文件里写 `false` 也无效。
工程加载时**不会自动执行任何指令**，一律要点按钮。

## 硬约束：`recorded` 决定有没有数据

信号的归档顺序 = `signals` 里 `recorded: true` 的排列顺序，这就是会话文件的列顺序。
没有归档就没有通道号，采集回调送不到它，曲线和状态卡会永远是空的。

所以：**被 `charts` 或 `cards` 引用的信号，`recorded` 必须为 `true`。**
违反时 `validate()` 直接报错；从文件加载时 `prune()` 会把这类引用静默摘掉，
保证打开工程后界面自洽，不会出现「建了图但一直不画线」。

改 `recorded` 或增删信号会让后面所有列号前移/后移，因此运行时统计会被清空，
状态卡回到 `--` 重新累积——这是刻意的，留着旧统计就会串台显示别的信号。

## 会话文件的列名

归档二进制格式没变（24 字节头里本来就存了 `channelCount` 和版本号），
列名由工程配置提供，导出 CSV/JSON 时用 `key`。
旧的 v2 会话仍然能打开：默认工程的 `key` 和重构前硬编码的列名逐字相同
（`crush_rate`, `impurity_rate`, `motor_speed`, `target_speed`, `actuator_position_pct`, `actuator_state`），
这一点由 `tests/test_projectconfig.cpp::archiveKeysMatchLegacyExportColumns` 守着。
