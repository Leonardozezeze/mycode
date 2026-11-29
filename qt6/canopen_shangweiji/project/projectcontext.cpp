#include "projectcontext.h"

#include <QFileInfo>

namespace
{
// 一帧按通道数补齐，缺失的通道填 NaN 而不是 0——
// 0 会被当成真实测量值画进曲线，NaN 才会正确断线。
SampleFrame normalizedFrame(const SampleFrame &frame, int channels)
{
    SampleFrame result;
    result.time = frame.time;
    result.values.resize(channels);
    result.values.fill(qQNaN());
    const int copy = qMin(channels, int(frame.values.size()));
    for (int i = 0; i < copy; ++i)
        result.values[i] = frame.values[i];
    return result;
}
} // namespace

ProjectContext::ProjectContext(QObject *parent) : QObject(parent)
{
    newProject();
}

void ProjectContext::newProject(ProjectConfig config)
{
    // 空配置说明调用方没有指定内容，用默认工作台兜底，
    // 保证任何时候界面都有可显示的结构。
    if (config.signalList.isEmpty() && config.charts.isEmpty() && config.cards.isEmpty())
        config = ProjectConfig::legacyDefault();
    m_path.clear();
    applyConfig(std::move(config));
    setDirty(false);
    emit projectPathChanged();
}

// 约定：凡是经 error 出参报告结果的函数，入口一律先 clear()。
// 否则上一次失败留下的文本会让下一次「成功」也被调用方判成失败。
bool ProjectContext::loadProject(const QString &path, QString &error)
{
    error.clear();
    auto config = ProjectConfig::load(path, error);
    if (!error.isEmpty())
        return false;
    m_path = path;
    applyConfig(std::move(config));
    setDirty(false);
    emit projectPathChanged();
    return true;
}

bool ProjectContext::saveProject(QString &error)
{
    error.clear();
    if (m_path.isEmpty())
    {
        error = QStringLiteral("工程还没有路径，请先另存为");
        return false;
    }
    return saveProjectAs(m_path, error);
}

bool ProjectContext::saveProjectAs(const QString &path, QString &error)
{
    error.clear();
    if (!m_config.save(path, error))
        return false;
    if (m_path != path)
    {
        m_path = path;
        emit projectPathChanged();
    }
    setDirty(false);
    return true;
}

QString ProjectContext::displayName() const
{
    // 优先用配置里用户自己写的 name——标题栏要能看出「这是哪套工作台」，
    // 而不是只显示文件名或一句「未命名工程」。
    // 用 QStringLiteral 而不是 fromLatin1：中文字面量是 UTF-8，
    // fromLatin1 会把它按单字节解码成乱码。
    const auto unnamed = QStringLiteral("未命名工程");
    if (!m_config.name.trimmed().isEmpty())
        return m_config.name.trimmed();
    if (m_path.isEmpty())
        return unnamed;
    const auto base = QFileInfo(m_path).completeBaseName();
    return base.isEmpty() ? unnamed : base;
}

bool ProjectContext::mutate(const std::function<void(ProjectConfig &)> &edit, QString &error)
{
    error.clear();
    const auto backup = m_config;
    edit(m_config);
    if (!m_config.validate(error))
    {
        m_config = backup; // 校验失败必须回滚，否则界面会拿着半套配置重建
        return false;
    }
    rebuildChannels();
    // 通道数或顺序可能变了，旧的实时值已经对不上列号，
    // 与其显示串台的数字，不如清空让状态卡回到 "--"。
    resetStatistics();
    setDirty(true);
    emit configChanged();
    return true;
}

void ProjectContext::applyConfig(ProjectConfig config)
{
    m_config = std::move(config);
    rebuildChannels();
    resetStatistics();
    emit configChanged();
}

void ProjectContext::rebuildChannels()
{
    m_channelIds.clear();
    m_channelIndex.clear();
    const auto recorded = m_config.recordedSignals();
    m_channelIds.reserve(recorded.size());
    for (int i = 0; i < recorded.size(); ++i)
    {
        m_channelIds.append(recorded[i]->id);
        m_channelIndex.insert(recorded[i]->id, i);
    }
}

void ProjectContext::setDirty(bool dirty)
{
    if (m_dirty == dirty)
        return;
    m_dirty = dirty;
    emit dirtyChanged(dirty);
}

void ProjectContext::publish(const SampleFrame &frame)
{
    const int channels = m_channelIds.size();
    if (channels == 0)
        return;
    const auto normalized = normalizedFrame(frame, channels);
    for (int i = 0; i < channels; ++i)
    {
        const double value = normalized.values[i];
        if (!qIsFinite(value))
            continue;
        auto &live = m_live[m_channelIds[i]];
        live.latest = value;
        live.ever = true;
        live.age.start();
        if (!qIsFinite(live.min) || value < live.min)
            live.min = value;
        if (!qIsFinite(live.max) || value > live.max)
            live.max = value;
        live.sum += value;
        ++live.count;
    }
    emit frameReady(normalized);
}

void ProjectContext::publishValue(const QString &signalId, double value)
{
    const auto it = m_channelIndex.constFind(signalId);
    if (it == m_channelIndex.constEnd())
        return; // 未归档的信号没有通道号，收不到采样
    SampleFrame frame;
    frame.values.resize(m_channelIds.size());
    frame.values.fill(qQNaN());
    frame.values[it.value()] = value;
    publish(frame);
}

double ProjectContext::value(const QString &signalId) const
{
    const auto it = m_live.constFind(signalId);
    return it == m_live.constEnd() ? qQNaN() : it->latest;
}

double ProjectContext::aggregate(const QString &signalId, StatusAggregate kind) const
{
    const auto it = m_live.constFind(signalId);
    if (it == m_live.constEnd() || !it->ever)
        return qQNaN();
    const auto &live = it.value();
    switch (kind)
    {
    case StatusAggregate::Average:
        return live.count > 0 ? live.sum / double(live.count) : qQNaN();
    case StatusAggregate::Minimum:
        return live.min;
    case StatusAggregate::Maximum:
        return live.max;
    case StatusAggregate::Delta:
        return qIsFinite(live.min) && qIsFinite(live.max) ? live.max - live.min : qQNaN();
    case StatusAggregate::Latest:
        break;
    }
    return live.latest;
}

qint64 ProjectContext::ageMs(const QString &signalId) const
{
    const auto it = m_live.constFind(signalId);
    if (it == m_live.constEnd() || !it->ever || !it->age.isValid())
        return -1;
    return it->age.elapsed();
}

bool ProjectContext::isStale(const QString &signalId, qint64 timeoutMs) const
{
    const auto age = ageMs(signalId);
    return age < 0 || age > timeoutMs;
}

bool ProjectContext::hasAnyValue() const
{
    for (auto it = m_live.constBegin(); it != m_live.constEnd(); ++it)
        if (it->ever)
            return true;
    return false;
}

const SignalDefinition *ProjectContext::definition(const QString &signalId) const
{
    return m_config.signal(signalId);
}

QString ProjectContext::formattedValue(const QString &signalId, StatusAggregate kind, bool useValueMap,
                                       bool showUnit) const
{
    const auto *definition = this->definition(signalId);
    const double value = aggregate(signalId, kind);
    if (!definition || !qIsFinite(value))
        return QStringLiteral("--");
    if (useValueMap)
    {
        // 命中文字映射时不再拼单位：「故障 %」这种显示没有意义。
        if (const auto *mapping = definition->findMapping(value); mapping && !mapping->text.isEmpty())
            return mapping->text;
    }
    const auto text = QString::number(value, 'f', qBound(0, definition->decimals, 6));
    return showUnit && !definition->unit.isEmpty() ? text + QLatin1Char(' ') + definition->unit : text;
}

QString ProjectContext::formatted(const StatusCardDefinition &card) const
{
    return formattedValue(card.signalId, card.aggregate, card.useValueMap, card.showUnit);
}

QString ProjectContext::mappedColorName(const QString &signalId) const
{
    const auto *definition = this->definition(signalId);
    if (!definition)
        return {};
    return definition->mappedColorName(value(signalId));
}

void ProjectContext::resetStatistics()
{
    m_live.clear();
}

void ProjectContext::setConnected(bool connected)
{
    if (m_connected == connected)
        return;
    m_connected = connected;
    emit connectionChanged(connected);
}
