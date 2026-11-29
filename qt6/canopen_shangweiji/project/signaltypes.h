#ifndef SIGNALTYPES_H
#define SIGNALTYPES_H

#include <QMetaType>
#include <QString>
#include <QStringList>
#include <QVector>
#include <QtNumeric>

// 可配置工作台的公共数据模型。
//
// 这里所有类型都是纯数据，不含 QWidget、不依赖采集后端，
// 因此可以放在 serial_wave_backend 里被界面和测试共用。
//
// 设计要点：一个信号只定义一次（SignalDefinition），拥有自己的
// 来源地址、换算、单位和显示方式。图表、状态卡和录制归档都只引用
// 信号的 id，不再依赖 telemetry.h 里写死的具名字段。
//
// 旧的 TelemetrySample/MachineStatus 路径（UART 二进制协议）继续保留，
// 由适配层把它的五路值发布成五个 SignalDefinition，界面只认信号表。

// 一帧采样：时间 + 按工程配置顺序排列的通道值。
// 某一路这一帧没有更新时填 NaN，绘图侧按断线处理。
struct SampleFrame
{
    double time = 0;
    QVector<double> values;

    bool isEmpty() const { return values.isEmpty(); }
};

// 跨线程队列连接和 QSignalSpy 都需要元类型注册。
Q_DECLARE_METATYPE(SampleFrame)

// 信号数据来源。CANopen 之外的来源用于兼容旧协议路径。
enum class SignalSource
{
    None = 0,      // 手工通道，只用于占位或离线数据
    CanopenTpdo,   // 由 TPDO 帧被动接收
    CanopenSdo,    // 由上位机轮询 SDO 读取
    LegacySerial,  // 旧 UART 二进制协议（ProtocolParser）
    LegacyCan      // 旧经典 CAN 自定义遥测
};

QString signalSourceName(SignalSource source);

// CANopen 侧的定位信息，和 CanopenClient::PdoField 一一对应。
// pdo 为零基偏移，与 CanopenClient::pdos() 的 key 相同；-1 表示未指定。
struct SignalAddress
{
    quint8 node = 0;
    int pdo = -1;
    quint16 index = 0;
    quint8 subindex = 0;
    int offset = 0; // 帧内位偏移
    int bits = 0;   // 字段位宽

    bool isValid() const { return index != 0 && bits > 0; }
    bool sameField(const SignalAddress &other) const
    {
        return node == other.node && pdo == other.pdo && index == other.index &&
               subindex == other.subindex && offset == other.offset && bits == other.bits;
    }
};

// 地址的显示文本，例如 "0x2000:00"。
QString signalAddressText(const SignalAddress &address);

// 数值到文字的映射，用于把设备上报的状态码显示成「待机/运行/故障」。
// 命中判断按精确整数值比较；color 为空时使用主题默认色。
struct ValueMapping
{
    double value = 0;
    QString text;
    QString color;
};

// 状态卡的统计方式。
enum class StatusAggregate
{
    Latest = 0, // 当前值
    Average,    // 本次会话均值
    Minimum,
    Maximum,
    Delta       // 最大 - 最小
};

QString statusAggregateName(StatusAggregate aggregate);

// 快捷指令类型。破坏性指令必须置 requireConfirm，
// 且工程加载时一律不自动执行。
enum class CommandKind
{
    SdoWrite = 0,
    SdoRead,
    RpdoSend,
    Nmt,
    SyncOnce,
    SyncStart,
    SyncStop,
    UartText,
    UartHex
};

QString commandKindName(CommandKind kind);

// 一条信号定义：来源 + 换算 + 显示。
struct SignalDefinition
{
    QString id;   // 工程内稳定标识，图表/状态卡/归档都引用它
    QString name; // 显示名，例如「含杂率」
    QString unit; // 例如「%」「rpm」，可为空
    // CSV/JSON 导出用的 ASCII 列名，例如 "impurity_rate"。
    // 为空时退回用 id，避免中文列名给下游脚本添麻烦。
    QString key;
    SignalSource source = SignalSource::None;
    SignalAddress address;
    quint16 dataType = 0; // CANopen 类型码，0 表示未知（按位宽推断）
    double scale = 1.0;   // 原始值 × scale + bias
    double bias = 0.0;
    int decimals = 2;
    QString color; // #RRGGBB，空则自动分配
    bool visible = true;
    bool recorded = true; // 是否写入会话归档
    QVector<ValueMapping> valueMap;

    // 原始位模式换算成工程量。
    double applyScale(double raw) const { return raw * scale + bias; }
    // 工程量还原成原始值，写 RPDO 时用。
    double removeScale(double value) const
    {
        return qFuzzyIsNull(scale) ? 0.0 : (value - bias) / scale;
    }

    QString legend() const { return unit.isEmpty() ? name : QStringLiteral("%1（%2）").arg(name, unit); }

    // 有 valueMap 时优先显示文字，否则按 decimals 显示数值。
    QString formatValue(double value) const;
    // 状态卡用的带单位文本。
    QString formatWithUnit(double value) const;
    // 命中 valueMap 时返回其颜色字符串（#RRGGBB），未命中或无效返回空。
    // 模型层不依赖 QtGui，转换 QColor 由界面负责。
    QString mappedColorName(double value) const;
    const ValueMapping *findMapping(double value) const;

    // 采集下拉框里的完整描述，例如「节点 0x05 · TPDO1 · 0x2000:00 · 位偏移 0」。
    QString describeSource() const;
};

// 一张图：标题 + 若干曲线 + Y 轴策略。多张图在波形区纵向排列。
struct ChartDefinition
{
    QString id;
    QString title;
    QStringList signalIds; // 曲线顺序即图例顺序
    bool autoY = true;
    double yMin = 0;
    double yMax = 1;
    int weight = 1; // 纵向占比，最小 1
    bool visible = true;

    int curveCount() const { return signalIds.size(); }
};

// 一张状态卡：绑定一个信号，选一种统计方式。
struct StatusCardDefinition
{
    QString id;
    QString title;         // 空则用信号名
    QString signalId;
    StatusAggregate aggregate = StatusAggregate::Latest;
    bool useValueMap = true; // 命中映射时显示文字而不是数字
    bool showUnit = true;
};

// 一个快捷指令按钮。
struct CommandDefinition
{
    QString id;
    QString label;
    CommandKind kind = CommandKind::SdoRead;
    quint8 node = 0;
    // SDO
    quint16 index = 0;
    quint8 subindex = 0;
    QString valueText; // 按目标类型解析，例如 "150" 或 "0x96"
    // RPDO
    int pdoNumber = 0;
    QStringList fieldValues;
    // NMT，取值同 CanopenClient::NmtCommand
    int nmtCommand = 0;
    // 周期 SYNC
    int syncPeriodMs = 100;
    int syncOverflow = 0;
    // UART
    QString payload;
    bool appendNewline = true;
    // 安全
    bool requireConfirm = false;
    QString confirmText;

    // NMT 复位和 PDO 参数改写会改变正在运行的设备，默认要求确认。
    bool isDestructive() const;
};

#endif // SIGNALTYPES_H
