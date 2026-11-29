# 迁移指南：Qt 上位机 → Rust 核心 + Web 前端

> 目标平台：Linux 工控机（SocketCAN）
> 编写日期：2026-11-29
> 状态：Qt 版冻结在当前状态（4 套测试全绿），作为迁移期的**对拍基准**

---

## 0. 这份指南的前提

需求已经从「工控机接个屏幕能控制」长成「屏幕控制 + 浏览器远程看 + 云平台 + 自定义模板」。

目标架构是 **Tauri 桌面壳 + 独立的 Rust 核心服务进程 + Web 前端**。

注意这不是三选一：**Tauri 要用**，本机双击图标就是一个正常软件，看不到浏览器和网址。
约束只有一条——**业务逻辑不许写进 `src-tauri`**，核心必须是能被独立启动的进程。
理由见 §1，最重要的一条是「窗口关掉，采集不能停」。

本指南不讨论云平台的具体实现（存储选型、鉴权、多租户），那些等真碰到再定。
只保证**架构不会堵死那条路**。

---

## 1. 目标架构

```
┌─ 工控机（Linux）───────────────────────────────────────┐
│                                                         │
│  station-core（独立进程）            Tauri 壳           │
│   · socketcan 收帧 / serialport      · WebView          │
│   · CANopen：心跳、NMT、EMCY、       · 系统托盘          │
│     expedited SDO、PDO 映射读取、    · 开机自启          │
│     SYNC                             · 单实例 / 全屏      │
│   · 本地二进制归档（断网照录）       · 原生文件对话框    │
│   · axum：REST + WebSocket              │               │
│   · 服务端按缩放级别抽稀                │               │
│         ↑                               │               │
│         └── ws://127.0.0.1:PORT ────────┘               │
│             （sidecar 启动时拉起 core）                  │
└────────────────────┬────────────────────────────────────┘
                     │ 同一个 REST/WS 端口
       ┌─────────────┼─────────────┬──────────────┐
    局域网浏览器     手机        别的工控机     云平台（以后）
```

前端是一份代码：**静态资源打包进 Tauri**（本地加载，不依赖网络），
**实时数据走 WebSocket 连 `127.0.0.1:PORT`**。远程浏览器则从 core 的 HTTP
拿同一份资源、连同一个 WS。两条路径用的是同一个前端、同一套协议。

### 为什么核心必须是独立进程，而不是塞进 `src-tauri`

| | 核心是独立进程 | 核心在 `src-tauri` command 里 |
|---|---|---|
| **关掉窗口** | **采集继续录** | **采集停了，数据断了** |
| 本机像不像软件 | 像（Tauri 壳，双击即开） | 像 |
| 局域网 / 手机看 | 直接连同一个端口 | **做不到** |
| 云平台 | 加个上传模块 | 得把核心整个拆出来重写 |
| core 崩溃 | 壳还在，能报错、能自动重启 | 整个 app 一起没 |
| 无界面场景（服务器/CI/对拍） | 直接跑 core | 跑不起来，必须有窗口 |

**第一条是决定性的。** 这是一台要长时间记录的工控机：操作员关掉窗口、
窗口崩了、或者只是想腾出屏幕干别的，采集都不能停。
逻辑在 `src-tauri` 里就做不到这一点——窗口和采集同生共死。

分开之后，窗口退化成一个**观察器**：关掉它、同时在车间另一台电脑的浏览器上看、
手机上瞄一眼，core 都在录，谁在看都不影响。

最后一条也实用：`crates/cli` 的对拍工具（§5）能直接调用 core 的逻辑，
不需要拉起 GUI。测试同理。

### 关于 WebKitGTK

Tauri 在 Linux 上依赖 WebKitGTK。这**不是**反对用 Tauri 的理由——
你自己控制工控机的系统镜像，pin 住 WebKitGTK 版本就行。
它真正危险的场景是往不认识的老系统/精简系统上部署，那不是你的情况。

需要留意的是历史上踩过的 dev 环境坑（Vite 只绑 `::1`、WebKit 走 `127.0.0.1`、
`http_proxy` 代理 loopback 导致白屏）：开发时把地址钉死并把 localhost 加进 `no_proxy`。

---

## 2. 资产盘点：搬什么，扔什么

### 直接搬走（难的部分，已经验证过）

| 现有资产 | 迁移后 |
|---|---|
| `project/signaltypes.h`、`project/projectconfig.cpp` | Rust `serde` 结构体 + TS 类型，**JSON schema 一字不改** |
| `project/projectcontext.cpp`（实时值/均值/最值/峰峰值/新鲜度） | 服务端的信号状态机 |
| `examples/*.json` + `examples/README.md` | `configs/`，schema 文档已经写好 |
| `sessionio.cpp:readSessionView` 的 **400 桶抽稀**（每桶留首尾 + 每路极值） | 服务端降采样，Web 图表必需；可换 LTTB 或 min/max 分桶 |
| `samplearchive.cpp` 的**二进制归档格式与容错**（24 字节头含 magic/version/channelCount/起始 UTC；flush 阈值；磁盘满后 `saveAs` 恢复；未写完的尾记录忽略） | 本地飞行记录仪，设计思路照搬 |
| `canopenclient.cpp` 的**协议知识**：心跳超时判定、SDO 中止码、PDO 映射读取的 preflight/verify 流程、NMT 状态机、EMCY 错误码表（`canopenconsole.cpp:emergencyDescription`） | Rust CANopen 实现 |
| `canopenobjectdictionary.cpp`：标准 OD + EDS 导入 + `formatValue`/`numericValue`/`parseValue`/`storageBytes` | Rust OD 模块 |
| `canopentpdotypes.cpp` 的**手动类型覆盖**（字典缺失时按 node/index/sub/bits 指定类型） | 同上，别丢，现场很需要 |
| `protocolparser.cpp` 的 UART 二进制帧格式（18 字节 `0xFF|4×float|0xEE`，23 字节扩展帧含行程 + 状态） | Rust 解析器 |
| `CommandDefinition.requireConfirm` + **配置文件关不掉**的强制确认 | 演化成服务端权限模型 |
| `ProjectConfig::legacyDefault()` 与守它的测试 | 迁移期回归基准 |

### 扔掉（Qt widget，重写更快）

`wavepanel.cpp`(56KB)、`wavepanel_analysis.cpp`、`statuspanel.cpp`、`canpanel.cpp`、
`serialpanel.cpp`、`uartterminal.cpp`、`commandbar.cpp`、`logpanel.cpp`、`recordingpanel.cpp`、
`configstatuspanel.cpp`、`shellcommanddialog.cpp`、`mainwindow.cpp`、`qcustomplot.*`、
`canopen/` 下所有 `*panel.cpp` 与 `canopenconsole.cpp`、`canopencommanddeck.cpp`。

**包括今天刚写的 `canopencommanddeck`**——它验证了「界面由配置生成」这条路走得通，
但 widget 本身是一次性的。它的测试 `tests/test_commanddeck.cpp` 里那几个断言
（加载示例工程后按钮必须正好是那 6 个、旧指令不许残留）值得在前端测试里复刻。

### 注意：uPlot 不比 QCustomPlot 弱

别把「Qt 画图强」当成留下的理由。uPlot 在流式大数据上更快更省内存。
绘图能力**不是** Qt 的优势项。

---

## 3. 新工程结构

```
canopen-station/
├── crates/
│   ├── protocol/        # ★ 上下位机共享：OD 定义、信号语义、帧格式、配置 schema
│   │                    #   包名 station-protocol
│   ├── core/            # 采集服务：CAN/串口、归档、抽稀、axum + WS
│   │                    #   包名 station-core
│   └── cli/             # 对拍/导出/校验配置（见 §5）包名 station-cli
├── web/                 # React 19 + TS + Vite + uPlot
├── configs/             # 工程 JSON（从旧 examples/ 搬来）
├── src-tauri/           # 桌面壳：窗口/托盘/自启，sidecar 拉起 station-core
└── docs/
```

`src-tauri` 里只允许出现三类代码：**窗口管理、托盘/自启、拉起与守护 core 进程**。
出现第四类就是走偏了。

> ⚠️ **包名不能叫 `core`**——`core` 是 Rust 保留 crate 名，`cargo add -p core` 会失败。
> 目录叫 `crates/core/` 没问题，但 `Cargo.toml` 里的 `name` 要写 `station-core`。
> `protocol` 同理建议加前缀，避免和别人的 crate 撞名。

`crates/protocol` 是这次迁移最大的结构性收益：
下位机（embassy）和上位机用**同一份** OD 与信号定义，两边不可能漂移。
你已有的 C+Rust FFI 工程约定可以直接套。

**协议解析逻辑归 Rust，前端只渲染。** 不要在 TS 里再实现一遍帧解码。

---

## 4. 分阶段

### P0 · 打通一条链路 ✅ 已完成（2026-11-29）

> 收 TPDO 帧 → Rust 服务 → WebSocket → 浏览器上一条实时曲线

- `socketcan` 4.0 收帧（`tokio` feature，`CanSocket` 实现 `Stream`）
- `axum` 0.8 自带 `ws` feature，不需要额外的 `tokio-tungstenite`
- **30Hz 快照广播，绝不逐帧推**：采集任务和推送任务解耦，总线跑 1000 帧/秒时浏览器仍只收 30 条/秒
- 前端 React 19 + uPlot，滚动窗口 60 秒，断线指数退避重连
- 不做归档、不做抽稀、不做配置、不做云平台

**已验证**（`vcan0` 隔离测试，不碰真总线）：

| 用例 | 结果 |
|---|---|
| `cansend vcan0 180#000060400000403F` | WS 收到 `[3.5, 0.75]` ✅ |
| `cansend vcan0 180#00002842000000BE` | WS 收到 `[42.0, -0.125]` ✅ 负数浮点正确 |
| `cansend vcan0 999#DEADBEEF` | 被 COB-ID 过滤，`frames` 不增 ✅ |
| 30 帧正弦波 | 曲线连续变化，lane1 恒为 lane0/2 ✅ |
| 经 Vite 代理连 `ws://127.0.0.1:5173/ws` | hello + batch 正常 ✅ |

这一步通了，架构就验证完了，剩下全是堆功能。

### P1 · 配置驱动

当前已支持 `station-core --config <工程.json>`、`GET/PUT /api/project`、
按 TPDO 映射解码、逐通道有效期，以及 React 按工程生成波形和状态卡。
两份可运行模板位于新工程的 `configs/`。网页「工程模板」支持导入、编辑 JSON、即时应用和下载当前工程。
下载的工程可在下次启动时通过 `--config` 加载。可视化编辑器已支持信号、图表和状态卡。
从诊断页读回 TPDO 映射后可以选字段并带入模板表单。浏览器与 `vcan0` 已验证
选字段、新建图表和状态卡、应用、下载，再从空白工程重新导入。
可视化模板还支持编辑信号状态码及颜色，以及 SDO、NMT、RPDO 和 SYNC 快捷指令。
已用浏览器和 `vcan0` 从空白模板创建波形、状态卡和指令，验证状态码颜色、SDO 应答及导入恢复。
TypeScript 类型生成待接入。

协议编解码复用 `canopen-rs` 0.6.1，Linux 传输继续使用 SocketCAN 4 + Tokio。
采集侧目前支持预定义连接集的 TPDO1–4。PDO 自定义 COB-ID 和映射发现留给后续协议接入。

- `crates/protocol` 里定义配置 schema（照抄 `project/signaltypes.h`）
- REST：`GET/PUT /api/project` 读取与热切换工程，模板文件由浏览器导入或下载
- 前端：信号表、图表、状态卡全部由配置生成
- 虚拟总线联调：`quality.json` 和 `feeder-demo.json` 之间切换，WebSocket 信号数按 2 → 5 → 2 更新，无效映射返回 422

### P2 · 采集与归档

已支持 `--record-dir` 本地录制。按工程选择归档列，收到匹配 TPDO 时保存稀疏采样，
切换工程后创建新会话。Rust 写入 `SWAVE001` v3 会话和同名 JSON 列定义，
`station-cli csv` 可导出旧 Qt v1/v2 及新 v3 会话。
已用 `vcan0` 验证模板轮转、正常退出后文件可读、缺失列留空。

- 归档读取忽略不完整的尾记录。读取兼容旧 Qt 会话，新 v3 会话由 Rust 工具读取
- 网页「历史回放」支持会话列表、拖选放大、时间区间和平移。用 `--history-dir` 读取已有文件，默认沿用 `--record-dir`。
- 历史查询最多分 400 个时间桶，保留首尾与各通道峰谷。区间 CSV 导出读取原始记录和配置列名。
- 已验证停止测试源后仍可查询录制数据，并用含峰谷和残缺尾记录的 Qt v1 格式样本验证抽稀与导出。网页 JSON 区间导出仍待接入。

### P3 · 状态卡与指令台

网页「CAN 通信配置」可枚举 SocketCAN 接口并热切换连接，显示实际波特率、内核总线状态和标准数据帧计数。
切换时清除实时值与心跳，停止周期 SYNC，收尾录制并保留当前模板。可用 `--no-can` 等待网页连接。
浏览器与 `vcan0` 已验证连接、断开、重连和归档分段。
拥有 `CAP_NET_ADMIN` 的本机服务可用面板设置实体经典 CAN 波特率。修改前需断开正在采集的接口，
原启用接口短暂关闭后重新启用。已验证权限提示、虚拟接口限制和失败后恢复启用的逻辑，真实硬件写入待联调。

网页已接入 CANopen 诊断页，显示节点心跳、NMT 状态、超时和最近 100 条 EMCY。
本机接口支持 expedited SDO 读写及 TPDO/RPDO 1–4 映射读回。TPDO 可与当前工程对照。
对象字典提供常用标准对象及按接口、节点导入的 EDS 条目。可搜索对象并填入 SDO 表单。
已用浏览器和 `vcan0` 验证 EDS 子索引、只读对象禁用写入、写入读回及 RPDO 映射。
`vcan0` 已验证心跳上线与超时、`0x1000:00` 原始字节及解码、SDO abort 和 TPDO1 读回。
网页「快捷指令」按工程生成按钮，支持 SDO 读写、单节点 NMT、RPDO 和单次或周期 SYNC。
修改类操作要求明确确认。切换工程会停止周期 SYNC，旧工程按钮的请求会被拒绝。
已用 `vcan0` 核对 SDO 应答、NMT 心跳、RPDO 载荷和 SYNC 计数轮转。
真机与旧 Qt 的逐项对拍、UART 指令仍待接入。

- 状态卡：latest/average/min/max/delta + valueMap 文字与颜色
- 指令台：SDO 读写、RPDO 发送、NMT、SYNC
- **权限模型**：见 §6

### P4 · 打包成软件（Tauri 壳）

- `src-tauri` 只做三件事：窗口、托盘/自启、拉起并守护 `station-core`
- sidecar：用 `externalBin` 把 `station-core` 打进安装包，启动时拉起、退出时收掉
- **关窗行为要显式设计**：默认收进托盘、core 继续采集；
  「停止采集」是菜单里的独立动作，不能和关窗口绑在一起
- 让 core 独立于登录：用 systemd unit 跑 core（开机即录，不需要有人登录点图标），
  Tauri 壳启动时先探测端口，core 已在跑就直接连，没在跑才自己拉起
- CAN 接口 up 的 unit：`ip link set can0 up type can bitrate 500000`
- 工控机屏幕用全屏 / kiosk 模式

### P5 · 云端（以后）

留好接口就行：本机无条件先落盘，云端连通性只影响「同步进度」，
绝不能影响采集。车间网络一定会断。

---

## 5. 对拍验证：这是迁移期最重要的实践

**不要靠「重新踩一遍硬件坑」来验证新实现。** Qt 版已经在真机上验证过，
把它当 oracle，两套同时接同一个设备做 diff。

SocketCAN 允许多个 socket 同时读同一个接口，所以 Qt 程序和 Rust 服务
**可以同时挂在 `can0` 上**，互不干扰。

具体做法：

1. `crates/cli` 加一个 `dump` 子命令，把解码后的信号值按帧输出成 JSONL 或 CSV
2. Qt 版用现成的「导出当前会话…」导 CSV（列名已经是 `crush_rate` 这套 ASCII key）
3. 两边同时录一段，`diff` 两个 CSV

对拍要覆盖的项：

- 每帧解码出的信号值（含 scale/bias、符号、REAL32 精度）
- 节点状态迁移（心跳超时、BootUp、PreOp、Op、Stopped）
- EMCY 事件与错误码描述
- TPDO/RPDO 映射读回结果（COB-ID、映射条目、传输类型、事件定时器）
- SDO 中止码的呈现

这比「AI 写完看着对」可靠得多，而且能抓住字节序、位宽、类型推断这类高频错误。

---

## 6. 安全边界（现在就要定，以后改很痛）

浏览器能访问的工业控制，写操作是要出事的。

- **远程一律只读**。NMT 复位、SDO 写入、PDO 参数改写默认只允许本机
- 写操作必须在**服务端**校验来源与权限，不是前端把按钮 `disabled` 掉
- 破坏性指令保留二段确认，且**配置文件关不掉**
  （旧版 `CommandDefinition::isDestructive()` 的判据可以直接搬：
  NMT 全部，以及写入 `0x1000`–`0x1FFF` 通信参数区的 SDO）
- 谁在什么时候按了哪个按钮，要能追溯（工业场景的审计需求）

本机 `localhost` 阶段可以先松，但**接口形状现在就要留出来**，
别等开放局域网时才发现鉴权没地方挂。

---

## 7. 明确的「别做」清单

- ❌ 不要把业务逻辑写进 `src-tauri` 的 command 里（壳只管窗口/托盘/拉起 core）
- ❌ **不要让「关窗口」等于「停采集」**——这是拆成两个进程的全部理由
- ❌ 不要一开始就上时序数据库（先本地二进制归档，够了再说）
- ❌ 不要在前端实现协议解析（协议归 Rust，前端只渲染）
- ❌ 不要把 1kHz 原始帧全量推给浏览器（服务端抽稀后再推）
- ❌ 不要在 Qt 版上继续加渲染层功能（状态卡、动态波形都别做了，做了就是扔）

---

## 8. Qt 版的收尾状态

冻结在此刻，保持可编译、测试全绿：

- 4 套测试：`serial_wave_tests`（原有大集合）、`project_config_tests`、
  `project_context_tests`、`command_deck_tests`
- `project/` 三层模型：`signaltypes` / `projectconfig` / `projectcontext`
- `examples/` 两份配置 + schema 文档
- CANopen 控制台含「快捷指令」页（配置驱动的验证性实现）

**这份代码的价值不在 widget，在于它是唯一经过真机验证的参考实现。**
迁移期间别删，也别改。

构建与测试：

```bash
cd /home/cassian/mycode/qt6/canopen_shangweiji
cmake -S . -B build-sandbox -DCMAKE_BUILD_TYPE=Debug -DCMAKE_EXPORT_COMPILE_COMMANDS=ON
cmake --build build-sandbox -j$(nproc)
cd build-sandbox && QT_QPA_PLATFORM=offscreen ctest --output-on-failure
```

> 注：`build/` 与 `build-sandbox/` 曾被外部清理过（Qt Creator reconfigure）。
> 另外 `~/mycode/qt6/Serial_Wave` 与本目录曾是字节相同的两份拷贝，
> git 仓库根在 `~/mycode`，只跟踪 `Serial_Wave`，本目录未跟踪。
> 动手前先确认在哪一份上。

---

## 9. 已知风险

| 风险 | 说明 | 缓解 |
|---|---|---|
| CANopen 诊断集成 | SDO 事务、超时和状态管理仍需接入采集服务 | 复用 `canopen-rs` 的协议类型和状态机，通过现有 SocketCAN 任务驱动 |
| WS 推流的吞吐与延迟 | 多节点高频时 JSON 序列化会成为瓶颈 | 消息信封设计成可替换载荷：控制消息用 JSON，采样批量用二进制（MessagePack 或裸小端）；P0 先用 JSON，别提前优化 |
| 前端实时绘图掉帧 | 浏览器不是 Qt | 服务端抽稀 + uPlot（Canvas，非 SVG）+ 批量追加；必要时降推送频率到 30–60Hz |
| 硬件相关的坑要重新踩 | PA11 配 AF_PP 导致 `HAL_CAN_Start` 卡死这类问题不在上位机侧，但现场联调仍会遇到 | 对拍（§5）能把「上位机解码错」和「固件/接线问题」区分开 |
| 归档格式兼容 | 旧 v1/v2 会话要能读 | 头部本来就有 version 和 channelCount，v3 用 sidecar 存列名，二进制格式不动 |
| WebKitGTK 版本漂移 | Tauri 在 Linux 用系统 WebKitGTK，系统升级后渲染行为可能变 | 工控机镜像自己控，pin 住版本；系统升级前跑一遍前端回归。这条可控，不是不用 Tauri 的理由 |

---

## 10. 当前状态与怎么跑

工程已建在 `~/mycode/canopen-station/`，P0 完成。

```bash
cd ~/mycode/canopen-station
cargo build                          # 后端
cd web && bun install && bun run dev # 前端，开发服务器 127.0.0.1:5173

# 另开一个终端跑 core（隔离测试用 vcan，别碰真总线）
./target/debug/station-core --interface vcan0 --listen 127.0.0.1:8787

# 发测试帧：lane0=100.0，lane1=0.2
cansend vcan0 180#0000C842CDCC4C3E
```

浏览器打开 `http://127.0.0.1:5173`。

core 的参数：

| 参数 | 默认 | 说明 |
|---|---|---|
| `-i, --interface` | `can0` | SocketCAN 接口名 |
| `--cob-id` | `0x180` | 监听的 COB-ID，十六进制（不带 `0x` 也按十六进制解） |
| `-l, --listen` | `127.0.0.1:8787` | HTTP/WS 监听地址 |
| `--push-hz` | `30` | 推送频率，1～240 |

`GET /healthz` 返回接口、COB-ID、已收帧数、实时帧率、在线客户端数，用来快速判断链路。

**Tauri 壳留到 P4 再套。** P0～P3 全程用浏览器开发——热重载快、DevTools 全、
不用反复打包，而前端代码一行都不用为「以后要进 Tauri」做妥协
（它从一开始就靠 WS 连 core，不靠 Tauri 的 IPC）。

### 下一步：P1 配置驱动

真机现场已经探明一条可用数据源：`can0` 上 **COB-ID `0x190`** 正在连续发 8 字节，
按小端 f32 解出约 `0.0227` 和 `0.0208`——正是破碎率/含杂率的 0～1 比例值（×100 = 2.27% / 2.08%）。
P1 就用它当第一个真实信号。

P1 要做的事：

1. `crates/protocol` 定义配置 schema，**照抄 `project/signaltypes.h`**（地址、位偏移、位宽、
   CANopen 类型码、scale/bias、valueMap、颜色）
2. 用 `ts-rs` 从 Rust 结构体生成 `.ts` 类型，前端不再手写协议类型
3. core 按信号定义解码，替换掉临时的 `decode::f32_lanes`
4. 前端图表/卡片改为由配置生成（`ChartDefinition` → 多张图，`StatusCardDefinition` → 卡片）
5. `GET/PUT /api/project` 加载与保存工程 JSON

---

## 11. 前端选型与纪律

**React 19 + TypeScript + Vite + uPlot。** 选型理由：生态最大、配置式仪表盘的现成件最多
（拖拽栅格、组件库），AI 生成质量也最高。

性能瓶颈不在框架：重活是 uPlot 在 Canvas 上画，不经过虚拟 DOM。

几条纪律：

- **不要引入 `@tauri-apps/api`。** 一旦用了 `invoke()`，前端就和壳耦合，
  「后期再套 Tauri」就不再免费。所有交互走 HTTP/WS
- **不要上 Next.js / SSR。** 局域网工业看板不需要服务端渲染，只会多一层复杂度。
  纯 Vite SPA
- **不要手写 TS 类型对应配置 JSON。** 用 `ts-rs` 从 Rust 生成，schema 不会两边漂移
- **拖拽栅格别自己写**，用框架无关的 `gridstack.js`
- **流式图表两条铁律**（已在 `web/src/Chart.tsx` 落实）：
  只有曲线定义变化才重建图表，数据更新一律 `setData`；
  `spanGaps: false` 让 `null` 画成断线，**绝不能把「没数据」画成 0 或连成线**

---

## 12. ARM 终端部署

计划要部署到 ARM 终端，交叉编译现在就规划好，别等部署时才发现：

```bash
rustup target add aarch64-unknown-linux-musl   # 静态链接，产出单个二进制，板子上零依赖
cargo install cross                            # docker 交叉编译，省掉手搭 sysroot
cross build --release --target aarch64-unknown-linux-musl -p station-core
```

- `socketcan` 走 netlink（`neli`），基本纯 Rust，交叉编译很干净
- ⚠️ **`tokio-serial` 在 Linux 上链接 libudev**，交叉编译要处理 sysroot——
  这是以后接串口时撞的第一个坑
- 前端 `bun run build` 产出纯静态文件，由 core 直接托管（`tower-http` 的 `ServeDir`），
  ARM 板上不需要 node 运行时
- 这也是「核心必须是独立服务」的又一个好处：同一个 core 二进制，
  工控机和 ARM 终端各跑一份，前端一份代码连谁都行

---

## 13. 已踩的坑（P0 期间）

| 坑 | 说明 |
|---|---|
| `pkill -f "target/debug/station-core"` 会杀掉自己的 shell | 命令行里含同样字符串，`-f` 匹配到了 bash 自身。用 `pgrep -a station-core` 先确认，或用更精确的模式 |
| `let (tx, _rx) = broadcast::channel(...)` | `_rx` 是**具名绑定，不会立即析构**，活到 main 结束。结果 `receiver_count()` 永远 ≥1：healthz 的 `clients` 虚高，且没客户端时也在白做序列化。改成 `let (tx, rx) = ...; drop(rx);` |
| `socketcan` 4.0 的 `data()` 和 `raw_id()` 分属两个 trait | `data()` 在 `EmbeddedFrame`，`raw_id()` 在 `Frame`，两个都要 `use` 进作用域 |
| `clap::value_parser!(f64).range(..)` 不存在 | 用自定义 `value_parser` 函数做范围校验 |
| uPlot 的 `Axis` 没有 `labelStroke` | 用 `stroke` 统一设置轴颜色 |
| 真机 `can0` 上有活设备 | 迁移期间**只用 `vcan0` 做发送测试**。往真总线发帧可能干扰正在运行的设备；只读监听是安全的 |
