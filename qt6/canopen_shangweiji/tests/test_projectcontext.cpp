#include "project/projectconfig.h"
#include "project/projectcontext.h"
#include "project/signaltypes.h"

#include <QSignalSpy>
#include <QTemporaryDir>
#include <QtTest>

// 工程运行时测试。
//
// 重点守三件事：
//   * 通道号来自「已归档信号的顺序」，配置一改必须整体重建，
//     否则状态卡会拿旧列号显示别的信号的数值（串台）；
//   * NaN 表示「这一帧没更新」，不能被当成 0 参与统计；
//   * mutate() 校验失败必须回滚，界面永远拿不到半套配置。
class TestProjectContext : public QObject
{
    Q_OBJECT

private slots:
    void defaultProjectUsesLegacyChannels();
    void publishUpdatesStatistics();
    void nanHolesDoNotPolluteStatistics();
    void publishValueTargetsSingleChannel();
    void unrecordedSignalReceivesNothing();
    void frameReadyIsNormalized();
    void mutateRollsBackOnInvalidConfig();
    void mutateResetsStatisticsAndRebuildsChannels();
    void formattedUsesValueMapAndUnit();
    void freshnessTracking();
    void saveLoadAndDirtyFlag();
    void connectionSignalFiresOnce();
};

namespace
{
SampleFrame makeFrame(std::initializer_list<double> values, double time = 0)
{
    SampleFrame frame;
    frame.time = time;
    frame.values = QVector<double>(values.begin(), values.end());
    return frame;
}
} // namespace

void TestProjectContext::defaultProjectUsesLegacyChannels()
{
    ProjectContext context;
    QCOMPARE(context.channelCount(), 6);
    QCOMPARE(context.channelIds().at(0), QStringLiteral("sig-crush"));
    QCOMPARE(context.channelIds().at(5), QStringLiteral("sig-actuator-state"));
    // 默认工程自带 name，标题栏直接显示它，而不是「未命名工程」或文件名。
    QCOMPARE(context.displayName(), QStringLiteral("破碎率 / 含杂率联调"));
    QVERIFY(!context.isDirty());
    QVERIFY(context.projectPath().isEmpty());
    QVERIFY(!context.hasAnyValue());
    // 从未收到数据时一律 "--"，不能显示 0。
    QCOMPARE(context.formattedValue(QStringLiteral("sig-crush"), StatusAggregate::Latest, false, true),
             QStringLiteral("--"));
    QVERIFY(qIsNaN(context.value(QStringLiteral("sig-crush"))));
    QVERIFY(qIsNaN(context.aggregate(QStringLiteral("sig-crush"), StatusAggregate::Average)));
}

void TestProjectContext::publishUpdatesStatistics()
{
    ProjectContext context;
    const QString crush = QStringLiteral("sig-crush");
    context.publish(makeFrame({1.0, qQNaN(), qQNaN(), qQNaN(), qQNaN(), qQNaN()}));
    context.publish(makeFrame({3.0, qQNaN(), qQNaN(), qQNaN(), qQNaN(), qQNaN()}));
    context.publish(makeFrame({2.0, qQNaN(), qQNaN(), qQNaN(), qQNaN(), qQNaN()}));

    QCOMPARE(context.value(crush), 2.0);
    QCOMPARE(context.aggregate(crush, StatusAggregate::Latest), 2.0);
    QCOMPARE(context.aggregate(crush, StatusAggregate::Average), 2.0);
    QCOMPARE(context.aggregate(crush, StatusAggregate::Minimum), 1.0);
    QCOMPARE(context.aggregate(crush, StatusAggregate::Maximum), 3.0);
    QCOMPARE(context.aggregate(crush, StatusAggregate::Delta), 2.0);
    QVERIFY(context.hasAnyValue());
    // 没收到过数据的通道仍然是 NaN。
    QVERIFY(qIsNaN(context.value(QStringLiteral("sig-rpm"))));
    QVERIFY(qIsNaN(context.aggregate(QStringLiteral("sig-rpm"), StatusAggregate::Average)));
}

void TestProjectContext::nanHolesDoNotPolluteStatistics()
{
    ProjectContext context;
    const QString crush = QStringLiteral("sig-crush");
    context.publish(makeFrame({qQNaN(), qQNaN(), qQNaN(), qQNaN(), qQNaN(), qQNaN()}));
    QVERIFY(qIsNaN(context.value(crush)));
    QVERIFY(!context.hasAnyValue());
    QCOMPARE(context.ageMs(crush), -1); // 全是空洞时不算「更新过」

    context.publish(makeFrame({5.0, qQNaN(), qQNaN(), qQNaN(), qQNaN(), qQNaN()}));
    context.publish(makeFrame({qQNaN(), qQNaN(), qQNaN(), qQNaN(), qQNaN(), qQNaN()}));
    // 空洞不能把 latest 冲成 NaN，也不能把 0 混进均值。
    QCOMPARE(context.value(crush), 5.0);
    QCOMPARE(context.aggregate(crush, StatusAggregate::Average), 5.0);
    QCOMPARE(context.aggregate(crush, StatusAggregate::Minimum), 5.0);
}

void TestProjectContext::publishValueTargetsSingleChannel()
{
    ProjectContext context;
    QSignalSpy spy(&context, &ProjectContext::frameReady);
    context.publishValue(QStringLiteral("sig-rpm"), 1450.0);
    QCOMPARE(spy.count(), 1);
    const auto frame = spy.at(0).at(0).value<SampleFrame>();
    QCOMPARE(frame.values.size(), 6);
    QCOMPARE(frame.values.at(2), 1450.0); // 实际转速是第 3 列
    QVERIFY(qIsNaN(frame.values.at(0)));
    QCOMPARE(context.value(QStringLiteral("sig-rpm")), 1450.0);
    // 只更新一路，其他路的统计不受影响。
    QVERIFY(qIsNaN(context.value(QStringLiteral("sig-crush"))));
}

void TestProjectContext::unrecordedSignalReceivesNothing()
{
    ProjectContext context;
    QString error;
    QVERIFY(context.mutate(
        [](ProjectConfig &config)
        {
            // 关闭归档前必须先把它从图表和卡片上摘下来。
            for (auto &chart : config.charts)
                chart.signalIds.removeAll(QStringLiteral("sig-rpm"));
            for (int i = config.cards.size() - 1; i >= 0; --i)
                if (config.cards[i].signalId == QStringLiteral("sig-rpm"))
                    config.cards.removeAt(i);
            config.signal(QStringLiteral("sig-rpm"))->recorded = false;
        },
        error));
    QVERIFY2(error.isEmpty(), qPrintable(error));
    QCOMPARE(context.channelCount(), 5);
    QVERIFY(!context.channelIds().contains(QStringLiteral("sig-rpm")));

    QSignalSpy spy(&context, &ProjectContext::frameReady);
    context.publishValue(QStringLiteral("sig-rpm"), 1450.0);
    QCOMPARE(spy.count(), 0); // 没有通道号，直接忽略
    QVERIFY(qIsNaN(context.value(QStringLiteral("sig-rpm"))));
    // 关闭归档后它也不再出现在导出列里。
    QVERIFY(!context.config().archiveKeys().contains(QStringLiteral("motor_speed")));
}

void TestProjectContext::frameReadyIsNormalized()
{
    ProjectContext context;
    QSignalSpy spy(&context, &ProjectContext::frameReady);
    // 通道数不足的帧要补齐，且补的是 NaN 不是 0。
    context.publish(makeFrame({1.5, 2.5}, 12.0));
    QCOMPARE(spy.count(), 1);
    const auto frame = spy.at(0).at(0).value<SampleFrame>();
    QCOMPARE(frame.values.size(), 6);
    QCOMPARE(frame.time, 12.0);
    QCOMPARE(frame.values.at(0), 1.5);
    QCOMPARE(frame.values.at(1), 2.5);
    for (int i = 2; i < 6; ++i)
        QVERIFY(qIsNaN(frame.values.at(i)));

    // 超出通道数的帧要截断，不能越界写。
    spy.clear();
    context.publish(makeFrame({1, 2, 3, 4, 5, 6, 7, 8}));
    QCOMPARE(spy.count(), 1);
    QCOMPARE(spy.at(0).at(0).value<SampleFrame>().values.size(), 6);

    // 一个信号都没有时不发帧，避免下游拿到空 vector。
    ProjectContext empty;
    QString error;
    QVERIFY(empty.mutate(
        [](ProjectConfig &config)
        {
            // 关闭归档前必须先解除图表/卡片引用，否则 validate 会拦下来。
            for (auto &chart : config.charts)
                chart.signalIds.clear();
            config.cards.clear();
            for (auto &signal : config.signalList)
                signal.recorded = false;
        },
        error));
    QVERIFY2(error.isEmpty(), qPrintable(error));
    QCOMPARE(empty.channelCount(), 0);
    QSignalSpy emptySpy(&empty, &ProjectContext::frameReady);
    empty.publish(makeFrame({1, 2, 3}));
    QCOMPARE(emptySpy.count(), 0);
}

void TestProjectContext::mutateRollsBackOnInvalidConfig()
{
    ProjectContext context;
    const auto before = context.config();
    QString error;
    // 把图表指向未归档的信号：validate 必须拦下来并回滚。
    const bool ok = context.mutate(
        [](ProjectConfig &config)
        {
            config.signal(QStringLiteral("sig-crush"))->recorded = false;
            // charts[0] 仍然引用 sig-crush，validate 必须因此失败
        },
        error);
    QVERIFY(!ok);
    QVERIFY(error.contains(QStringLiteral("未开启归档")));
    QCOMPARE(context.config().toJsonBytes(), before.toJsonBytes());
    QVERIFY(!context.isDirty()); // 失败的修改不该把工程标脏
    QCOMPARE(context.channelCount(), 6);
}

void TestProjectContext::mutateResetsStatisticsAndRebuildsChannels()
{
    ProjectContext context;
    context.publish(makeFrame({1.0, 2.0, 3.0, 4.0, 5.0, 6.0}));
    QCOMPARE(context.value(QStringLiteral("sig-crush")), 1.0);

    QSignalSpy configSpy(&context, &ProjectContext::configChanged);
    QSignalSpy dirtySpy(&context, &ProjectContext::dirtyChanged);
    QString error;
    // 删掉一路信号，后面所有列号都会前移。
    QVERIFY(context.mutate([](ProjectConfig &config) { config.removeSignal(QStringLiteral("sig-impurity")); },
                           error));
    QCOMPARE(configSpy.count(), 1);
    QCOMPARE(dirtySpy.count(), 1);
    QCOMPARE(dirtySpy.at(0).at(0).toBool(), true);
    QVERIFY(context.isDirty());
    QCOMPARE(context.channelCount(), 5);
    QCOMPARE(context.channelIds().at(1), QStringLiteral("sig-rpm"));
    // 旧统计必须清掉：列号已经变了，留着就是串台数据。
    QVERIFY(!context.hasAnyValue());
    QVERIFY(qIsNaN(context.value(QStringLiteral("sig-crush"))));
    // 被删信号的图表曲线和状态卡引用一并消失。
    for (const auto &chart : context.config().charts)
        QVERIFY(!chart.signalIds.contains(QStringLiteral("sig-impurity")));
    for (const auto &card : context.config().cards)
        QVERIFY(card.signalId != QStringLiteral("sig-impurity"));
}

void TestProjectContext::formattedUsesValueMapAndUnit()
{
    ProjectContext context;
    context.publish(makeFrame({2.5, qQNaN(), qQNaN(), qQNaN(), qQNaN(), 6.0}));

    const auto *crush = context.config().signal(QStringLiteral("sig-crush"));
    QVERIFY(crush != nullptr);
    StatusCardDefinition card;
    card.signalId = QStringLiteral("sig-crush");
    card.aggregate = StatusAggregate::Latest;
    card.useValueMap = false;
    card.showUnit = true;
    QCOMPARE(context.formatted(card), QStringLiteral("2.50 %"));
    card.showUnit = false;
    QCOMPARE(context.formatted(card), QStringLiteral("2.50"));

    // 状态码走 valueMap：显示文字，且不拼单位。
    card.signalId = QStringLiteral("sig-actuator-state");
    card.useValueMap = true;
    card.showUnit = true;
    QCOMPARE(context.formatted(card), QStringLiteral("故障"));
    QCOMPARE(context.mappedColorName(QStringLiteral("sig-actuator-state")), QStringLiteral("#E5484D"));
    // 关掉 valueMap 就回到裸数字。
    card.useValueMap = false;
    QCOMPARE(context.formatted(card), QStringLiteral("6"));

    // 均值卡片
    context.publish(makeFrame({4.5, qQNaN(), qQNaN(), qQNaN(), qQNaN(), qQNaN()}));
    card.signalId = QStringLiteral("sig-crush");
    card.aggregate = StatusAggregate::Average;
    card.useValueMap = false;
    card.showUnit = true;
    QCOMPARE(context.formatted(card), QStringLiteral("3.50 %")); // (2.5 + 4.5) / 2

    // 不存在的信号
    QCOMPARE(context.formattedValue(QStringLiteral("没有这个"), StatusAggregate::Latest, false, true),
             QStringLiteral("--"));
}

void TestProjectContext::freshnessTracking()
{
    ProjectContext context;
    const QString crush = QStringLiteral("sig-crush");
    QCOMPARE(context.ageMs(crush), -1);
    QVERIFY(context.isStale(crush, 1000)); // 从未更新即视为过期

    context.publish(makeFrame({1.0, qQNaN(), qQNaN(), qQNaN(), qQNaN(), qQNaN()}));
    QVERIFY(context.ageMs(crush) >= 0);
    QVERIFY(!context.isStale(crush, 60'000));
    QTest::qWait(5);
    QVERIFY(context.isStale(crush, 1)); // 超过阈值即视为过期

    // resetStatistics 清掉新鲜度和取值，但配置和通道顺序保持不变。
    const auto channels = context.channelIds();
    context.resetStatistics();
    QCOMPARE(context.channelIds(), channels);
    QCOMPARE(context.ageMs(crush), -1);
    QVERIFY(qIsNaN(context.value(crush)));
    QVERIFY(!context.hasAnyValue());
}

void TestProjectContext::saveLoadAndDirtyFlag()
{
    QTemporaryDir dir;
    QVERIFY(dir.isValid());
    const auto path = dir.filePath(QStringLiteral("工作台.json"));

    ProjectContext context;
    QString error;
    // 还没路径时直接保存必须失败并给出提示，不能静默丢配置。
    QVERIFY(!context.saveProject(error));
    QVERIFY(error.contains(QStringLiteral("另存为")));

    QVERIFY(context.mutate([](ProjectConfig &config) { config.name = QStringLiteral("新项目"); }, error));
    QVERIFY(context.isDirty());
    QVERIFY(context.saveProjectAs(path, error));
    QVERIFY(!context.isDirty());
    QCOMPARE(context.projectPath(), path);
    QCOMPARE(context.displayName(), QStringLiteral("新项目")); // 配置里的 name 优先于文件名

    QSignalSpy pathSpy(&context, &ProjectContext::projectPathChanged);
    QVERIFY(context.saveProject(error)); // 路径没变，不该重复发信号
    QCOMPARE(pathSpy.count(), 0);

    // 另存到别处后要能原样读回。
    ProjectContext reloaded;
    QVERIFY(reloaded.loadProject(path, error));
    QCOMPARE(reloaded.config().name, QStringLiteral("新项目"));
    QCOMPARE(reloaded.channelIds(), context.channelIds());
    QVERIFY(!reloaded.isDirty());
    QCOMPARE(reloaded.displayName(), QStringLiteral("新项目"));

    // 加载失败不能改动当前工程。
    const auto before = reloaded.config().toJsonBytes();
    QVERIFY(!reloaded.loadProject(dir.filePath(QStringLiteral("不存在.json")), error));
    QVERIFY(!error.isEmpty());
    QCOMPARE(reloaded.config().toJsonBytes(), before);
}

void TestProjectContext::connectionSignalFiresOnce()
{
    ProjectContext context;
    QSignalSpy spy(&context, &ProjectContext::connectionChanged);
    QVERIFY(!context.isConnected());
    context.setConnected(false); // 状态没变，不该发信号
    QCOMPARE(spy.count(), 0);
    context.setConnected(true);
    QCOMPARE(spy.count(), 1);
    QCOMPARE(spy.at(0).at(0).toBool(), true);
    QVERIFY(context.isConnected());
    context.setConnected(true);
    QCOMPARE(spy.count(), 1);
}

QTEST_GUILESS_MAIN(TestProjectContext)
#include "test_projectcontext.moc"
