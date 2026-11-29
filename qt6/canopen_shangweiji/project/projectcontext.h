#ifndef PROJECTCONTEXT_H
#define PROJECTCONTEXT_H

#include "projectconfig.h"
#include "signaltypes.h"

#include <QElapsedTimer>
#include <QHash>
#include <QObject>
#include <QStringList>
#include <functional>

// 工程运行时：配置的持有者 + 各路信号的实时值与统计。
//
// 界面面板（波形、状态卡、指令台）不各自存配置，全部订阅这里，
// 这样「一个信号只配置一次」才真正成立：改一次定义，所有面板同步。
//
// 线程约定：和 CanopenClient/ProtocolParser 一样跑在 GUI 线程，
// 采集回调直接调用 publish()。耗时的归档读写仍由 WavePanel 的
// 后台 worker 负责，这里不碰文件 IO（除了工程配置的存取）。
class ProjectContext : public QObject
{
    Q_OBJECT
public:
    explicit ProjectContext(QObject *parent = nullptr);

    // ---- 工程生命周期 ----
    // 新建工程；config 为空时用 legacyDefault() 兜底。
    void newProject(ProjectConfig config = {});
    bool loadProject(const QString &path, QString &error);
    bool saveProject(QString &error);
    bool saveProjectAs(const QString &path, QString &error);
    QString projectPath() const { return m_path; }
    QString displayName() const;
    bool isDirty() const { return m_dirty; }

    const ProjectConfig &config() const { return m_config; }
    int channelCount() const { return m_channelIds.size(); }
    // 归档列顺序的信号 id，WavePanel 按这个顺序写会话文件。
    const QStringList &channelIds() const { return m_channelIds; }

    // 修改配置的唯一入口：回调里改，返回后统一校验、重建通道并发信号。
    // 校验失败会回滚改动并把原因写进 error，配置保持可用状态。
    bool mutate(const std::function<void(ProjectConfig &)> &edit, QString &error);

    // ---- 实时值 ----
    // 采集侧推送一帧，values 按 channelIds() 顺序，未更新的通道填 NaN。
    void publish(const SampleFrame &frame);
    // 单路更新（例如 SDO 轮询读回一个对象），内部补成全宽帧。
    void publishValue(const QString &signalId, double value);

    double value(const QString &signalId) const;
    double aggregate(const QString &signalId, StatusAggregate kind) const;
    // 距上次更新的毫秒数，从未更新返回 -1。
    qint64 ageMs(const QString &signalId) const;
    bool isStale(const QString &signalId, qint64 timeoutMs) const;
    bool hasAnyValue() const;

    // 显示用文本，走信号自己的 decimals 和 valueMap。
    QString formattedValue(const QString &signalId, StatusAggregate kind, bool useValueMap,
                           bool showUnit) const;
    // 按状态卡定义取显示文本，卡片面板直接调这个即可。
    QString formatted(const StatusCardDefinition &card) const;
    QString mappedColorName(const QString &signalId) const;
    const SignalDefinition *definition(const QString &signalId) const;

    // 新建会话/清空数据时调用：清掉统计和新鲜度，保留配置。
    void resetStatistics();
    void setConnected(bool connected);
    bool isConnected() const { return m_connected; }

signals:
    // 信号/图表/卡片/指令定义变化，面板需要重建而不是增量刷新。
    void configChanged();
    void projectPathChanged();
    void dirtyChanged(bool dirty);
    // 一帧采集数据就绪，通道顺序与 channelIds() 一致。
    void frameReady(const SampleFrame &frame);
    void connectionChanged(bool connected);

private:
    struct LiveSignal
    {
        double latest = qQNaN();
        qint64 count = 0;
        double sum = 0;
        double min = qQNaN();
        double max = qQNaN();
        QElapsedTimer age;
        bool ever = false;
    };

    void applyConfig(ProjectConfig config);
    void rebuildChannels();
    void setDirty(bool dirty);

    ProjectConfig m_config;
    QString m_path;
    bool m_dirty = false;
    bool m_connected = false;
    QStringList m_channelIds;          // 归档列顺序
    QHash<QString, int> m_channelIndex; // 信号 id → 列号
    QHash<QString, LiveSignal> m_live;
};

#endif // PROJECTCONTEXT_H
