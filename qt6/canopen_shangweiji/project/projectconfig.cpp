#include "projectconfig.h"

#include <QFile>
#include <QJsonArray>
#include <QJsonDocument>
#include <QSaveFile>
#include <QRegularExpression>

namespace
{
// 配置文件是要给人手改的，所以 index/dataType 这类 CANopen 数值
// 一律写成 0x 前缀的十六进制字符串；读取时同时接受字符串和数字。
QString toHex(quint32 value, int digits)
{
    return QStringLiteral("0x") +
           QString::number(value, 16).rightJustified(digits, QLatin1Char('0')).toUpper();
}

quint32 fromHex(const QJsonValue &value, quint32 fallback = 0)
{
    if (value.isDouble())
        return quint32(value.toDouble());
    if (!value.isString())
        return fallback;
    const auto text = value.toString().trimmed().remove(QLatin1Char(' '));
    if (text.isEmpty())
        return fallback;
    bool ok = false;
    if (text.startsWith(QStringLiteral("0x"), Qt::CaseInsensitive))
    {
        const auto result = text.mid(2).toUInt(&ok, 16);
        return ok ? result : fallback;
    }
    // 不带前缀时按十六进制理解（CANopen 习惯），失败再退回十进制。
    const auto hex = text.toUInt(&ok, 16);
    if (ok)
        return hex;
    const auto decimal = text.toUInt(&ok, 10);
    return ok ? decimal : fallback;
}

QString sourceKey(SignalSource source)
{
    switch (source)
    {
    case SignalSource::CanopenTpdo:
        return QStringLiteral("canopenTpdo");
    case SignalSource::CanopenSdo:
        return QStringLiteral("canopenSdo");
    case SignalSource::LegacySerial:
        return QStringLiteral("legacySerial");
    case SignalSource::LegacyCan:
        return QStringLiteral("legacyCan");
    case SignalSource::None:
        break;
    }
    return QStringLiteral("none");
}

SignalSource sourceFromKey(const QString &key)
{
    if (key == QLatin1String("canopenTpdo"))
        return SignalSource::CanopenTpdo;
    if (key == QLatin1String("canopenSdo"))
        return SignalSource::CanopenSdo;
    if (key == QLatin1String("legacySerial"))
        return SignalSource::LegacySerial;
    if (key == QLatin1String("legacyCan"))
        return SignalSource::LegacyCan;
    return SignalSource::None;
}

QString aggregateKey(StatusAggregate aggregate)
{
    switch (aggregate)
    {
    case StatusAggregate::Average:
        return QStringLiteral("average");
    case StatusAggregate::Minimum:
        return QStringLiteral("min");
    case StatusAggregate::Maximum:
        return QStringLiteral("max");
    case StatusAggregate::Delta:
        return QStringLiteral("delta");
    case StatusAggregate::Latest:
        break;
    }
    return QStringLiteral("latest");
}

StatusAggregate aggregateFromKey(const QString &key)
{
    if (key == QLatin1String("average"))
        return StatusAggregate::Average;
    if (key == QLatin1String("min"))
        return StatusAggregate::Minimum;
    if (key == QLatin1String("max"))
        return StatusAggregate::Maximum;
    if (key == QLatin1String("delta"))
        return StatusAggregate::Delta;
    return StatusAggregate::Latest;
}

QString commandKey(CommandKind kind)
{
    switch (kind)
    {
    case CommandKind::SdoWrite:
        return QStringLiteral("sdoWrite");
    case CommandKind::SdoRead:
        return QStringLiteral("sdoRead");
    case CommandKind::RpdoSend:
        return QStringLiteral("rpdoSend");
    case CommandKind::Nmt:
        return QStringLiteral("nmt");
    case CommandKind::SyncOnce:
        return QStringLiteral("syncOnce");
    case CommandKind::SyncStart:
        return QStringLiteral("syncStart");
    case CommandKind::SyncStop:
        return QStringLiteral("syncStop");
    case CommandKind::UartText:
        return QStringLiteral("uartText");
    case CommandKind::UartHex:
        return QStringLiteral("uartHex");
    }
    return QStringLiteral("sdoRead");
}

CommandKind commandFromKey(const QString &key)
{
    if (key == QLatin1String("sdoWrite"))
        return CommandKind::SdoWrite;
    if (key == QLatin1String("rpdoSend"))
        return CommandKind::RpdoSend;
    if (key == QLatin1String("nmt"))
        return CommandKind::Nmt;
    if (key == QLatin1String("syncOnce"))
        return CommandKind::SyncOnce;
    if (key == QLatin1String("syncStart"))
        return CommandKind::SyncStart;
    if (key == QLatin1String("syncStop"))
        return CommandKind::SyncStop;
    if (key == QLatin1String("uartText"))
        return CommandKind::UartText;
    if (key == QLatin1String("uartHex"))
        return CommandKind::UartHex;
    return CommandKind::SdoRead;
}

QJsonObject addressToJson(const SignalAddress &address)
{
    return QJsonObject{
        {QStringLiteral("node"), int(address.node)},
        {QStringLiteral("pdo"), address.pdo},
        {QStringLiteral("index"), toHex(address.index, 4)},
        {QStringLiteral("subindex"), int(address.subindex)},
        {QStringLiteral("offset"), address.offset},
        {QStringLiteral("bits"), address.bits},
    };
}

SignalAddress addressFromJson(const QJsonObject &object)
{
    SignalAddress address;
    address.node = quint8(object.value(QStringLiteral("node")).toDouble());
    address.pdo = object.value(QStringLiteral("pdo")).toDouble(-1);
    address.index = quint16(fromHex(object.value(QStringLiteral("index"))));
    address.subindex = quint8(object.value(QStringLiteral("subindex")).toDouble());
    address.offset = object.value(QStringLiteral("offset")).toInt();
    address.bits = object.value(QStringLiteral("bits")).toInt();
    return address;
}

QJsonArray valueMapToJson(const QVector<ValueMapping> &mappings)
{
    QJsonArray array;
    for (const auto &mapping : mappings)
    {
        QJsonObject object{{QStringLiteral("value"), mapping.value},
                           {QStringLiteral("text"), mapping.text}};
        if (!mapping.color.isEmpty())
            object.insert(QStringLiteral("color"), mapping.color);
        array.append(object);
    }
    return array;
}

QVector<ValueMapping> valueMapFromJson(const QJsonValue &value)
{
    QVector<ValueMapping> mappings;
    for (const auto &entry : value.toArray())
    {
        const auto object = entry.toObject();
        ValueMapping mapping;
        mapping.value = object.value(QStringLiteral("value")).toDouble();
        mapping.text = object.value(QStringLiteral("text")).toString();
        mapping.color = object.value(QStringLiteral("color")).toString();
        mappings.append(mapping);
    }
    return mappings;
}

QJsonObject signalToJson(const SignalDefinition &signal)
{
    QJsonObject object{
        {QStringLiteral("id"), signal.id},
        {QStringLiteral("name"), signal.name},
        {QStringLiteral("source"), sourceKey(signal.source)},
        {QStringLiteral("scale"), signal.scale},
        {QStringLiteral("bias"), signal.bias},
        {QStringLiteral("decimals"), signal.decimals},
        {QStringLiteral("visible"), signal.visible},
        {QStringLiteral("recorded"), signal.recorded},
    };
    if (!signal.unit.isEmpty())
        object.insert(QStringLiteral("unit"), signal.unit);
    if (!signal.key.isEmpty())
        object.insert(QStringLiteral("key"), signal.key);
    if (!signal.color.isEmpty())
        object.insert(QStringLiteral("color"), signal.color);
    if (signal.source == SignalSource::CanopenTpdo || signal.source == SignalSource::CanopenSdo)
    {
        object.insert(QStringLiteral("address"), addressToJson(signal.address));
        object.insert(QStringLiteral("dataType"), toHex(signal.dataType, 4));
    }
    if (!signal.valueMap.isEmpty())
        object.insert(QStringLiteral("valueMap"), valueMapToJson(signal.valueMap));
    return object;
}

SignalDefinition signalFromJson(const QJsonObject &object, QString &error)
{
    SignalDefinition signal;
    signal.id = object.value(QStringLiteral("id")).toString();
    if (signal.id.isEmpty())
    {
        error = QStringLiteral("信号缺少 id");
        return signal;
    }
    signal.name = object.value(QStringLiteral("name")).toString();
    signal.unit = object.value(QStringLiteral("unit")).toString();
    signal.key = object.value(QStringLiteral("key")).toString();
    signal.source = sourceFromKey(object.value(QStringLiteral("source")).toString());
    signal.scale = object.value(QStringLiteral("scale")).toDouble(1.0);
    signal.bias = object.value(QStringLiteral("bias")).toDouble(0.0);
    signal.decimals = object.value(QStringLiteral("decimals")).toInt(2);
    signal.color = object.value(QStringLiteral("color")).toString();
    signal.visible = object.value(QStringLiteral("visible")).toBool(true);
    signal.recorded = object.value(QStringLiteral("recorded")).toBool(true);
    signal.valueMap = valueMapFromJson(object.value(QStringLiteral("valueMap")));
    if (object.contains(QStringLiteral("address")))
        signal.address = addressFromJson(object.value(QStringLiteral("address")).toObject());
    if (object.contains(QStringLiteral("dataType")))
        signal.dataType = quint16(fromHex(object.value(QStringLiteral("dataType"))));
    if (signal.name.isEmpty())
        signal.name = signal.id;
    if (!qIsFinite(signal.scale))
        signal.scale = 1.0;
    if (!qIsFinite(signal.bias))
        signal.bias = 0.0;
    return signal;
}

QJsonObject chartToJson(const ChartDefinition &chart)
{
    QJsonArray ids;
    for (const auto &id : chart.signalIds)
        ids.append(id);
    return QJsonObject{
        {QStringLiteral("id"), chart.id},
        {QStringLiteral("title"), chart.title},
        {QStringLiteral("signalIds"), ids},
        {QStringLiteral("autoY"), chart.autoY},
        {QStringLiteral("yMin"), chart.yMin},
        {QStringLiteral("yMax"), chart.yMax},
        {QStringLiteral("weight"), chart.weight},
        {QStringLiteral("visible"), chart.visible},
    };
}

ChartDefinition chartFromJson(const QJsonObject &object)
{
    ChartDefinition chart;
    chart.id = object.value(QStringLiteral("id")).toString();
    chart.title = object.value(QStringLiteral("title")).toString();
    for (const auto &entry : object.value(QStringLiteral("signalIds")).toArray())
        chart.signalIds.append(entry.toString());
    chart.autoY = object.value(QStringLiteral("autoY")).toBool(true);
    chart.yMin = object.value(QStringLiteral("yMin")).toDouble(0);
    chart.yMax = object.value(QStringLiteral("yMax")).toDouble(1);
    chart.weight = qMax(1, object.value(QStringLiteral("weight")).toInt(1));
    chart.visible = object.value(QStringLiteral("visible")).toBool(true);
    return chart;
}

QJsonObject cardToJson(const StatusCardDefinition &card)
{
    return QJsonObject{
        {QStringLiteral("id"), card.id},
        {QStringLiteral("title"), card.title},
        {QStringLiteral("signalId"), card.signalId},
        {QStringLiteral("aggregate"), aggregateKey(card.aggregate)},
        {QStringLiteral("useValueMap"), card.useValueMap},
        {QStringLiteral("showUnit"), card.showUnit},
    };
}

StatusCardDefinition cardFromJson(const QJsonObject &object)
{
    StatusCardDefinition card;
    card.id = object.value(QStringLiteral("id")).toString();
    card.title = object.value(QStringLiteral("title")).toString();
    card.signalId = object.value(QStringLiteral("signalId")).toString();
    card.aggregate = aggregateFromKey(object.value(QStringLiteral("aggregate")).toString());
    card.useValueMap = object.value(QStringLiteral("useValueMap")).toBool(true);
    card.showUnit = object.value(QStringLiteral("showUnit")).toBool(true);
    return card;
}

QJsonObject commandToJson(const CommandDefinition &command)
{
    QJsonObject object{
        {QStringLiteral("id"), command.id},
        {QStringLiteral("label"), command.label},
        {QStringLiteral("kind"), commandKey(command.kind)},
        {QStringLiteral("node"), toHex(command.node, 2)},
    };
    switch (command.kind)
    {
    case CommandKind::SdoWrite:
    case CommandKind::SdoRead:
        object.insert(QStringLiteral("index"), toHex(command.index, 4));
        object.insert(QStringLiteral("subindex"), int(command.subindex));
        if (command.kind == CommandKind::SdoWrite)
            object.insert(QStringLiteral("valueText"), command.valueText);
        break;
    case CommandKind::RpdoSend:
        object.insert(QStringLiteral("pdoNumber"), command.pdoNumber);
        if (!command.fieldValues.isEmpty())
        {
            QJsonArray values;
            for (const auto &value : command.fieldValues)
                values.append(value);
            object.insert(QStringLiteral("fieldValues"), values);
        }
        break;
    case CommandKind::Nmt:
        object.insert(QStringLiteral("nmtCommand"), command.nmtCommand);
        break;
    case CommandKind::SyncStart:
        object.insert(QStringLiteral("syncPeriodMs"), command.syncPeriodMs);
        object.insert(QStringLiteral("syncOverflow"), command.syncOverflow);
        break;
    case CommandKind::UartText:
    case CommandKind::UartHex:
        object.insert(QStringLiteral("payload"), command.payload);
        if (command.kind == CommandKind::UartText)
            object.insert(QStringLiteral("appendNewline"), command.appendNewline);
        break;
    case CommandKind::SyncOnce:
    case CommandKind::SyncStop:
        break;
    }
    if (command.requireConfirm)
        object.insert(QStringLiteral("requireConfirm"), true);
    if (!command.confirmText.isEmpty())
        object.insert(QStringLiteral("confirmText"), command.confirmText);
    return object;
}

CommandDefinition commandFromJson(const QJsonObject &object)
{
    CommandDefinition command;
    command.id = object.value(QStringLiteral("id")).toString();
    command.label = object.value(QStringLiteral("label")).toString();
    command.kind = commandFromKey(object.value(QStringLiteral("kind")).toString());
    command.node = quint8(fromHex(object.value(QStringLiteral("node"))));
    command.index = quint16(fromHex(object.value(QStringLiteral("index"))));
    command.subindex = quint8(object.value(QStringLiteral("subindex")).toDouble());
    command.valueText = object.value(QStringLiteral("valueText")).toString();
    command.pdoNumber = object.value(QStringLiteral("pdoNumber")).toInt();
    for (const auto &entry : object.value(QStringLiteral("fieldValues")).toArray())
        command.fieldValues.append(entry.toString());
    command.nmtCommand = object.value(QStringLiteral("nmtCommand")).toInt();
    command.syncPeriodMs = object.value(QStringLiteral("syncPeriodMs")).toInt(100);
    command.syncOverflow = object.value(QStringLiteral("syncOverflow")).toInt();
    command.payload = object.value(QStringLiteral("payload")).toString();
    command.appendNewline = object.value(QStringLiteral("appendNewline")).toBool(true);
    command.confirmText = object.value(QStringLiteral("confirmText")).toString();
    // 破坏性指令的确认要求不允许被配置文件关掉：
    // 工程文件是纯文本，谁都能改，NMT 复位却会让正在跑的机器停下来。
    command.requireConfirm = object.value(QStringLiteral("requireConfirm")).toBool(false) ||
                             command.isDestructive();
    return command;
}

// 默认工作台的信号，顺序与重构前 telemetry.h 的通道顺序一致，
// 保证老会话文件按列号仍然对得上。
SignalDefinition legacySignal(const QString &id, const QString &key, const QString &name,
                              const QString &unit, int decimals, bool visible)
{
    SignalDefinition signal;
    signal.id = id;
    signal.key = key;
    signal.name = name;
    signal.unit = unit;
    signal.decimals = decimals;
    signal.visible = visible;
    signal.source = SignalSource::LegacySerial;
    return signal;
}
} // namespace

const SignalDefinition *ProjectConfig::signal(const QString &id) const
{
    for (const auto &candidate : signalList)
        if (candidate.id == id)
            return &candidate;
    return nullptr;
}

SignalDefinition *ProjectConfig::signal(const QString &id)
{
    for (auto &candidate : signalList)
        if (candidate.id == id)
            return &candidate;
    return nullptr;
}

int ProjectConfig::signalIndex(const QString &id) const
{
    for (int i = 0; i < signalList.size(); ++i)
        if (signalList[i].id == id)
            return i;
    return -1;
}

QVector<const SignalDefinition *> ProjectConfig::recordedSignals() const
{
    QVector<const SignalDefinition *> result;
    for (const auto &candidate : signalList)
        if (candidate.recorded)
            result.append(&candidate);
    return result;
}

int ProjectConfig::archiveChannel(const QString &signalId) const
{
    const auto recorded = recordedSignals();
    for (int i = 0; i < recorded.size(); ++i)
        if (recorded[i]->id == signalId)
            return i;
    return -1;
}

QStringList ProjectConfig::archiveKeys() const
{
    QStringList keys;
    for (const auto *signal : recordedSignals())
        keys.append(signal->key.isEmpty() ? signal->id : signal->key);
    return keys;
}

QString ProjectConfig::createId(const QString &prefix) const
{
    static const QRegularExpression pattern(QStringLiteral("^([a-zA-Z]+)-(\\d+)$"));
    int next = 1;
    // pattern 是静态存储期，lambda 直接引用即可，不需要（也不能）按引用捕获。
    const auto bump = [&next, &prefix](const QString &id)
    {
        const auto match = pattern.match(id);
        if (match.hasMatch() && match.captured(1) == prefix)
            next = qMax(next, match.captured(2).toInt() + 1);
    };
    for (const auto &candidate : signalList)
        bump(candidate.id);
    for (const auto &candidate : charts)
        bump(candidate.id);
    for (const auto &candidate : cards)
        bump(candidate.id);
    for (const auto &candidate : commands)
        bump(candidate.id);
    return QStringLiteral("%1-%2").arg(prefix).arg(next);
}

QString ProjectConfig::addSignal(SignalDefinition signal)
{
    if (signal.id.isEmpty())
        signal.id = createId(QStringLiteral("sig"));
    else if (this->signal(signal.id))
        signal.id = createId(QStringLiteral("sig"));
    if (signal.name.isEmpty())
        signal.name = signal.id;
    signalList.append(signal);
    return signal.id;
}

bool ProjectConfig::removeSignal(const QString &id)
{
    const int index = signalIndex(id);
    if (index < 0)
        return false;
    signalList.removeAt(index);
    for (auto &chart : charts)
        chart.signalIds.removeAll(id);
    for (int i = cards.size() - 1; i >= 0; --i)
        if (cards[i].signalId == id)
            cards.removeAt(i);
    return true;
}

bool ProjectConfig::removeChart(const QString &id)
{
    for (int i = 0; i < charts.size(); ++i)
        if (charts[i].id == id)
        {
            charts.removeAt(i);
            return true;
        }
    return false;
}

bool ProjectConfig::removeCard(const QString &id)
{
    for (int i = 0; i < cards.size(); ++i)
        if (cards[i].id == id)
        {
            cards.removeAt(i);
            return true;
        }
    return false;
}

bool ProjectConfig::removeCommand(const QString &id)
{
    for (int i = 0; i < commands.size(); ++i)
        if (commands[i].id == id)
        {
            commands.removeAt(i);
            return true;
        }
    return false;
}

// 约定：凡是经 error 出参报告结果的函数，入口一律先 clear()。
// 否则上一次失败留下的文本会让下一次「成功」也被调用方判成失败。
bool ProjectConfig::validate(QString &error) const
{
    error.clear();
    QStringList ids;
    for (const auto &candidate : signalList)
    {
        if (candidate.id.isEmpty())
        {
            error = QStringLiteral("存在没有 id 的信号");
            return false;
        }
        if (ids.contains(candidate.id))
        {
            error = QStringLiteral("信号 id 重复：%1").arg(candidate.id);
            return false;
        }
        ids.append(candidate.id);
        if ((candidate.source == SignalSource::CanopenTpdo || candidate.source == SignalSource::CanopenSdo) &&
            !candidate.address.isValid())
        {
            error = QStringLiteral("信号 %1 的来源是 CANopen，但对象地址无效").arg(candidate.name);
            return false;
        }
    }
    // 未开启归档的信号不会分到通道号，publish() 永远送不到它，
    // 曲线和卡片会一直是空的。这种情况宁可加载时就报错，也不要静默显示 "--"。
    const auto checkReference = [this, &ids, &error](const QString &owner, const QString &id)
    {
        if (!ids.contains(id))
        {
            error = QStringLiteral("%1 引用了不存在的信号 %2").arg(owner, id);
            return false;
        }
        if (!signal(id)->recorded)
        {
            error = QStringLiteral("%1 引用的信号 %2 未开启归档").arg(owner, signal(id)->name);
            return false;
        }
        return true;
    };
    for (const auto &chart : charts)
        for (const auto &id : chart.signalIds)
            if (!checkReference(QStringLiteral("图表 %1").arg(chart.title), id))
                return false;
    for (const auto &card : cards)
        if (!card.signalId.isEmpty() &&
            !checkReference(QStringLiteral("状态卡 %1").arg(card.title), card.signalId))
            return false;
    return true;
}

int ProjectConfig::prune()
{
    int removed = 0;
    // 只有已归档的信号才有通道号，才可能收到采样值。
    // 引用了不存在或未归档信号的曲线/卡片一律清掉，
    // 和 validate() 的判据保持一致，避免加载后界面静默显示空白曲线。
    QStringList ids;
    for (const auto &candidate : signalList)
        if (candidate.recorded)
            ids.append(candidate.id);
    for (auto &chart : charts)
    {
        for (int i = chart.signalIds.size() - 1; i >= 0; --i)
            if (!ids.contains(chart.signalIds[i]))
            {
                chart.signalIds.removeAt(i);
                ++removed;
            }
    }
    for (int i = cards.size() - 1; i >= 0; --i)
        if (!cards[i].signalId.isEmpty() && !ids.contains(cards[i].signalId))
        {
            cards.removeAt(i);
            ++removed;
        }
    return removed;
}

QJsonObject ProjectConfig::toJson() const
{
    QJsonArray signalArray, chartArray, cardArray, commandArray;
    for (const auto &signal : signalList)
        signalArray.append(signalToJson(signal));
    for (const auto &chart : charts)
        chartArray.append(chartToJson(chart));
    for (const auto &card : cards)
        cardArray.append(cardToJson(card));
    for (const auto &command : commands)
        commandArray.append(commandToJson(command));
    return QJsonObject{
        {QStringLiteral("format"), currentFormat},
        {QStringLiteral("name"), name},
        {QStringLiteral("signals"), signalArray},
        {QStringLiteral("charts"), chartArray},
        {QStringLiteral("cards"), cardArray},
        {QStringLiteral("commands"), commandArray},
    };
}

ProjectConfig ProjectConfig::fromJson(const QJsonObject &root, QString &error)
{
    error.clear();
    ProjectConfig config;
    const int format = root.value(QStringLiteral("format")).toInt(0);
    if (format <= 0 || format > currentFormat)
    {
        error = QStringLiteral("配置格式版本 %1 不受支持（当前 %2）").arg(format).arg(currentFormat);
        return config;
    }
    config.name = root.value(QStringLiteral("name")).toString();
    for (const auto &entry : root.value(QStringLiteral("signals")).toArray())
    {
        const auto signal = signalFromJson(entry.toObject(), error);
        if (!error.isEmpty())
            return {};
        if (config.signal(signal.id))
        {
            error = QStringLiteral("信号 id 重复：%1").arg(signal.id);
            return {};
        }
        config.signalList.append(signal);
    }
    for (const auto &entry : root.value(QStringLiteral("charts")).toArray())
        config.charts.append(chartFromJson(entry.toObject()));
    for (const auto &entry : root.value(QStringLiteral("cards")).toArray())
        config.cards.append(cardFromJson(entry.toObject()));
    for (const auto &entry : root.value(QStringLiteral("commands")).toArray())
        config.commands.append(commandFromJson(entry.toObject()));
    // 手工编辑很容易留下悬空引用，加载时清掉而不是直接拒绝打开工程。
    config.prune();
    return config;
}

QByteArray ProjectConfig::toJsonBytes() const
{
    return QJsonDocument(toJson()).toJson(QJsonDocument::Indented);
}

bool ProjectConfig::save(const QString &path, QString &error) const
{
    if (!validate(error))
        return false;
    QSaveFile file(path);
    if (!file.open(QIODevice::WriteOnly))
    {
        error = file.errorString();
        return false;
    }
    file.write(toJsonBytes());
    if (!file.commit())
    {
        error = file.errorString();
        return false;
    }
    return true;
}

ProjectConfig ProjectConfig::load(const QString &path, QString &error)
{
    QFile file(path);
    if (!file.open(QIODevice::ReadOnly))
    {
        error = file.errorString();
        return {};
    }
    QJsonParseError parseError{};
    const auto document = QJsonDocument::fromJson(file.readAll(), &parseError);
    if (parseError.error != QJsonParseError::NoError || !document.isObject())
    {
        error = QStringLiteral("JSON 解析失败：%1").arg(parseError.errorString());
        return {};
    }
    return fromJson(document.object(), error);
}

ProjectConfig ProjectConfig::legacyDefault()
{
    ProjectConfig config;
    config.name = QStringLiteral("破碎率 / 含杂率联调");

    // 通道顺序必须和 telemetry.h 的 sampleChannelCount 六路一致，
    // 这样重构前录制的 v2 会话按列号仍然能正确对上。
    const QString crushId = QStringLiteral("sig-crush");
    const QString impurityId = QStringLiteral("sig-impurity");
    const QString rpmId = QStringLiteral("sig-rpm");
    const QString targetRpmId = QStringLiteral("sig-target-rpm");
    const QString strokeId = QStringLiteral("sig-stroke");
    const QString stateId = QStringLiteral("sig-actuator-state");

    auto crush = legacySignal(crushId, QStringLiteral("crush_rate"), QStringLiteral("破碎率"),
                              QStringLiteral("%"), 2, true);
    crush.scale = 100.0; // 设备上报 0～1 的比例，界面统一用百分数
    auto impurity = legacySignal(impurityId, QStringLiteral("impurity_rate"), QStringLiteral("含杂率"),
                                 QStringLiteral("%"), 2, true);
    impurity.scale = 100.0;
    auto rpm = legacySignal(rpmId, QStringLiteral("motor_speed"), QStringLiteral("实际转速"),
                            QStringLiteral("rpm"), 0, true);
    auto targetRpm = legacySignal(targetRpmId, QStringLiteral("target_speed"), QStringLiteral("目标转速"),
                                  QStringLiteral("rpm"), 0, true);
    auto stroke = legacySignal(strokeId, QStringLiteral("actuator_position_pct"),
                               QStringLiteral("推杆行程"), QStringLiteral("%"), 1, true);
    auto state = legacySignal(stateId, QStringLiteral("actuator_state"), QStringLiteral("推杆状态"),
                              QString(), 0, false);
    state.valueMap = {
        {0, QStringLiteral("未知"), QString()},
        {1, QStringLiteral("已停止"), QStringLiteral("#8B8D98")},
        {2, QStringLiteral("伸出中"), QStringLiteral("#3E63DD")},
        {3, QStringLiteral("缩回中"), QStringLiteral("#00A2C7")},
        {4, QStringLiteral("完全缩回"), QStringLiteral("#46A758")},
        {5, QStringLiteral("完全伸出"), QStringLiteral("#46A758")},
        {6, QStringLiteral("故障"), QStringLiteral("#E5484D")},
    };
    config.signalList = {crush, impurity, rpm, targetRpm, stroke, state};

    // 三张子图与 plotGraphCounts{2,2,1} 和 wavepanel.h 的 m_fixedY 默认值对应。
    config.charts = {
        ChartDefinition{QStringLiteral("chart-quality"), QStringLiteral("品质"),
                        {crushId, impurityId}, false, 0, 20, 1, true},
        ChartDefinition{QStringLiteral("chart-speed"), QStringLiteral("转速"),
                        {rpmId, targetRpmId}, false, 0, 3000, 1, true},
        ChartDefinition{QStringLiteral("chart-stroke"), QStringLiteral("推杆"),
                        {strokeId}, false, 0, 100, 1, true},
    };

    config.cards = {
        StatusCardDefinition{QStringLiteral("card-crush"), QString(), crushId, StatusAggregate::Latest, false, true},
        StatusCardDefinition{QStringLiteral("card-crush-avg"), QStringLiteral("平均破碎率"), crushId,
                             StatusAggregate::Average, false, true},
        StatusCardDefinition{QStringLiteral("card-impurity"), QString(), impurityId,
                             StatusAggregate::Latest, false, true},
        StatusCardDefinition{QStringLiteral("card-impurity-avg"), QStringLiteral("平均含杂率"), impurityId,
                             StatusAggregate::Average, false, true},
        StatusCardDefinition{QStringLiteral("card-rpm"), QString(), rpmId, StatusAggregate::Latest, false, true},
        StatusCardDefinition{QStringLiteral("card-target-rpm"), QString(), targetRpmId,
                             StatusAggregate::Latest, false, true},
        StatusCardDefinition{QStringLiteral("card-stroke"), QString(), strokeId,
                             StatusAggregate::Latest, false, true},
        StatusCardDefinition{QStringLiteral("card-state"), QString(), stateId,
                             StatusAggregate::Latest, true, false},
    };

    const auto nmt = [&config](const QString &label, int command, bool destructive)
    {
        CommandDefinition entry;
        entry.id = config.createId(QStringLiteral("cmd"));
        entry.label = label;
        entry.kind = CommandKind::Nmt;
        entry.nmtCommand = command;
        entry.requireConfirm = destructive;
        if (destructive)
            entry.confirmText = QStringLiteral("该命令会改变设备运行状态，确认继续？");
        config.commands.append(entry);
    };
    nmt(QStringLiteral("启动节点"), 1, true);
    nmt(QStringLiteral("停止节点"), 2, true);
    nmt(QStringLiteral("进入预操作"), 128, true);
    nmt(QStringLiteral("复位节点"), 129, true);
    nmt(QStringLiteral("复位通信"), 130, true);

    CommandDefinition readDeviceType;
    readDeviceType.id = config.createId(QStringLiteral("cmd"));
    readDeviceType.label = QStringLiteral("读设备类型 0x1000");
    readDeviceType.kind = CommandKind::SdoRead;
    readDeviceType.index = 0x1000;
    config.commands.append(readDeviceType);

    CommandDefinition syncOnce;
    syncOnce.id = config.createId(QStringLiteral("cmd"));
    syncOnce.label = QStringLiteral("发送单次 SYNC");
    syncOnce.kind = CommandKind::SyncOnce;
    config.commands.append(syncOnce);

    CommandDefinition syncStart;
    syncStart.id = config.createId(QStringLiteral("cmd"));
    syncStart.label = QStringLiteral("启动周期 SYNC");
    syncStart.kind = CommandKind::SyncStart;
    syncStart.syncPeriodMs = 100;
    config.commands.append(syncStart);

    CommandDefinition syncStop;
    syncStop.id = config.createId(QStringLiteral("cmd"));
    syncStop.label = QStringLiteral("停止周期 SYNC");
    syncStop.kind = CommandKind::SyncStop;
    config.commands.append(syncStop);

    return config;
}
