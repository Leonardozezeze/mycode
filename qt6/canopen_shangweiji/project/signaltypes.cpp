#include "signaltypes.h"
#include "canframe.h"

#include <QtMath>

namespace
{
// 状态码由 float 换算而来时可能有微小误差，取最近的映射而不是精确比较。
constexpr double mappingTolerance = 0.5;
}

QString signalSourceName(SignalSource source)
{
    switch (source)
    {
    case SignalSource::CanopenTpdo:
        return QStringLiteral("CANopen TPDO");
    case SignalSource::CanopenSdo:
        return QStringLiteral("CANopen SDO");
    case SignalSource::LegacySerial:
        return QStringLiteral("UART 协议帧");
    case SignalSource::LegacyCan:
        return QStringLiteral("经典 CAN 遥测");
    case SignalSource::None:
        break;
    }
    return QStringLiteral("手工通道");
}

QString signalAddressText(const SignalAddress &address)
{
    if (!address.isValid())
        return QStringLiteral("—");
    return formatCanHexValue(address.index, 4) + QLatin1Char(':') +
           formatCanHexValue(address.subindex, 2).mid(2);
}

QString statusAggregateName(StatusAggregate aggregate)
{
    switch (aggregate)
    {
    case StatusAggregate::Average:
        return QStringLiteral("平均值");
    case StatusAggregate::Minimum:
        return QStringLiteral("最小值");
    case StatusAggregate::Maximum:
        return QStringLiteral("最大值");
    case StatusAggregate::Delta:
        return QStringLiteral("峰峰值");
    case StatusAggregate::Latest:
        break;
    }
    return QStringLiteral("当前值");
}

QString commandKindName(CommandKind kind)
{
    switch (kind)
    {
    case CommandKind::SdoWrite:
        return QStringLiteral("SDO 写入");
    case CommandKind::SdoRead:
        return QStringLiteral("SDO 读取");
    case CommandKind::RpdoSend:
        return QStringLiteral("RPDO 发送");
    case CommandKind::Nmt:
        return QStringLiteral("NMT 命令");
    case CommandKind::SyncOnce:
        return QStringLiteral("单次 SYNC");
    case CommandKind::SyncStart:
        return QStringLiteral("启动周期 SYNC");
    case CommandKind::SyncStop:
        return QStringLiteral("停止周期 SYNC");
    case CommandKind::UartText:
        return QStringLiteral("UART 文本");
    case CommandKind::UartHex:
        return QStringLiteral("UART HEX");
    }
    return QStringLiteral("未知指令");
}

const ValueMapping *SignalDefinition::findMapping(double value) const
{
    if (valueMap.isEmpty() || !qIsFinite(value))
        return nullptr;
    const ValueMapping *best = nullptr;
    double bestDistance = mappingTolerance;
    for (const auto &mapping : valueMap)
    {
        const double distance = qAbs(value - mapping.value);
        if (distance < bestDistance)
        {
            bestDistance = distance;
            best = &mapping;
        }
    }
    return best;
}

QString SignalDefinition::formatValue(double value) const
{
    if (!qIsFinite(value))
        return QStringLiteral("--");
    if (const auto *mapping = findMapping(value))
    {
        if (!mapping->text.isEmpty())
            return mapping->text;
    }
    return QString::number(value, 'f', qBound(0, decimals, 6));
}

QString SignalDefinition::formatWithUnit(double value) const
{
    if (!qIsFinite(value))
        return QStringLiteral("--");
    if (findMapping(value))
        return formatValue(value); // 文字状态不带单位
    const auto text = formatValue(value);
    return unit.isEmpty() ? text : text + QLatin1Char(' ') + unit;
}

QString SignalDefinition::mappedColorName(double value) const
{
    const auto *mapping = findMapping(value);
    return mapping ? mapping->color : QString();
}

QString SignalDefinition::describeSource() const
{
    switch (source)
    {
    case SignalSource::CanopenTpdo:
        return QStringLiteral("节点 %1 · TPDO%2 · %3 · 位偏移 %4")
            .arg(formatCanopenNodeId(address.node))
            .arg(address.pdo + 1)
            .arg(signalAddressText(address))
            .arg(address.offset);
    case SignalSource::CanopenSdo:
        return QStringLiteral("节点 %1 · SDO %2")
            .arg(formatCanopenNodeId(address.node), signalAddressText(address));
    case SignalSource::LegacySerial:
    case SignalSource::LegacyCan:
    case SignalSource::None:
        break;
    }
    return signalSourceName(source);
}

bool CommandDefinition::isDestructive() const
{
    switch (kind)
    {
    case CommandKind::Nmt:
        // Start / Stop / PreOperational 会改变设备运行状态，
        // ResetNode(129) / ResetCommunication(130) 还会清掉设备配置。
        return true;
    case CommandKind::SdoWrite:
        // 通信参数区（0x1400-0x1BFF）和 NMT 相关对象改写会影响整机联网。
        return index >= 0x1000 && index < 0x2000;
    case CommandKind::RpdoSend:
    case CommandKind::SyncStart:
    case CommandKind::SyncStop:
    case CommandKind::SyncOnce:
    case CommandKind::SdoRead:
    case CommandKind::UartText:
    case CommandKind::UartHex:
        break;
    }
    return false;
}
