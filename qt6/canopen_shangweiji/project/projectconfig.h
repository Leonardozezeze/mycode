#ifndef PROJECTCONFIG_H
#define PROJECTCONFIG_H

#include "signaltypes.h"

#include <QByteArray>
#include <QJsonObject>
#include <QString>
#include <QVector>

// 工程配置：信号表 + 图表布局 + 状态卡 + 快捷指令，可整体存成 JSON 文件。
//
// 归档列顺序 = recordedSignals() 的顺序，会话文件因此是自描述的
// （列名写在同名 sidecar JSON 里，二进制格式本身不变，旧 v2 会话仍可打开）。
//
// 这个类只做数据和序列化，不碰任何界面；界面改动配置后调用 changed()
// 通知各面板重建。
class ProjectConfig
{
public:
    static constexpr int currentFormat = 1;

    ProjectConfig() = default;

    // 复现重构前的固定界面：五路信号 + 三张图 + 状态卡 + NMT/SYNC 指令。
    // 新建工程或配置文件缺失时用它兜底，保证旧项目开箱即用。
    static ProjectConfig legacyDefault();

    QString name;
    // 注意：不能叫 signals。Qt 把 signals 宏定义成 public（qobjectdefs.h），
    // 成员名会被展开成 config.public 而编译失败。JSON 里的键名仍是 "signals"。
    QVector<SignalDefinition> signalList;
    QVector<ChartDefinition> charts;
    QVector<StatusCardDefinition> cards;
    QVector<CommandDefinition> commands;

    // ---- 查询 ----
    const SignalDefinition *signal(const QString &id) const;
    SignalDefinition *signal(const QString &id);
    int signalIndex(const QString &id) const;

    // 参与归档的信号，顺序即会话文件的列顺序。
    QVector<const SignalDefinition *> recordedSignals() const;
    // 信号在归档里的列号，未参与归档返回 -1。
    int archiveChannel(const QString &signalId) const;
    // 参与归档的列名，用于 CSV/JSON 导出和 sidecar。
    QStringList archiveKeys() const;

    // 生成工程内唯一的 id，例如 "sig-3"。
    QString createId(const QString &prefix) const;

    // ---- 增删 ----
    // 追加信号并返回其 id；id 为空时自动生成。
    QString addSignal(SignalDefinition signal);
    // 删除信号，同时清掉图表曲线和状态卡里的引用。返回是否删掉。
    bool removeSignal(const QString &id);
    bool removeChart(const QString &id);
    bool removeCard(const QString &id);
    bool removeCommand(const QString &id);

    // 悬空引用（指向已删除信号）会让图表画不出曲线，
    // 保存前和手工编辑后都应校验一次。
    bool validate(QString &error) const;
    // 丢弃悬空引用，返回清理条数。
    int prune();

    // ---- 序列化 ----
    QJsonObject toJson() const;
    static ProjectConfig fromJson(const QJsonObject &root, QString &error);
    QByteArray toJsonBytes() const;
    bool save(const QString &path, QString &error) const;
    static ProjectConfig load(const QString &path, QString &error);
};

#endif // PROJECTCONFIG_H
