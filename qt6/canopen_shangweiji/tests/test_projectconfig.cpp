#include "project/projectconfig.h"
#include "project/signaltypes.h"

#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QTemporaryDir>
#include <QTemporaryFile>
#include <QtTest>

// 可配置工作台的数据模型测试。
//
// 这里守的是重构期间最容易悄悄坏掉的几件事：
//   * 默认工程的归档列顺序必须和重构前 sessionio.cpp 里硬编码的
//     CSV 列名逐字相同，否则老会话回放和新导出都会错位；
//   * 图表布局必须复现 plotGraphCounts{2,2,1} 和 wavepanel 的三组固定 Y 轴；
//   * 配置文件要能手工编辑：十六进制宽容解析、悬空引用自动清理；
//   * 破坏性指令的二次确认不允许被配置文件关掉。
class TestProjectConfig : public QObject
{
    Q_OBJECT

private slots:
    void legacyDefaultMatchesOldChannelOrder();
    void legacyDefaultMatchesOldChartLayout();
    void archiveKeysMatchLegacyExportColumns();
    void jsonRoundTrip();
    void hexFieldsAcceptMultipleForms();
    void destructiveCommandAlwaysRequiresConfirm();
    void pruneRemovesDanglingReferences();
    void validateRejectsDuplicateIds();
    void unrecordedSignalCannotBeCharted();
    void removeSignalCascades();
    void createIdIsUnique();
    void valueMapFormatsStatusText();
    void scaleRoundTrip();
    void saveAndLoadFile();
};

namespace
{
// 重构前 sessionio.cpp exportSession() 里写死的列名。
const QStringList legacyExportKeys{QStringLiteral("crush_rate"), QStringLiteral("impurity_rate"),
                                   QStringLiteral("motor_speed"), QStringLiteral("target_speed"),
                                   QStringLiteral("actuator_position_pct"),
                                   QStringLiteral("actuator_state")};
}

void TestProjectConfig::legacyDefaultMatchesOldChannelOrder()
{
    const auto config = ProjectConfig::legacyDefault();
    QCOMPARE(config.signalList.size(), 6);
    // telemetry.h 的 sampleChannelCount 六路顺序：破碎率、含杂率、实际转速、
    // 目标转速、推杆行程百分数、推杆状态码。
    QCOMPARE(config.signalList[0].name, QStringLiteral("破碎率"));
    QCOMPARE(config.signalList[1].name, QStringLiteral("含杂率"));
    QCOMPARE(config.signalList[2].name, QStringLiteral("实际转速"));
    QCOMPARE(config.signalList[3].name, QStringLiteral("目标转速"));
    QCOMPARE(config.signalList[4].name, QStringLiteral("推杆行程"));
    QCOMPARE(config.signalList[5].name, QStringLiteral("推杆状态"));
    // 破碎率/含杂率上报 0～1 比例，界面统一百分数。
    QCOMPARE(config.signalList[0].scale, 100.0);
    QCOMPARE(config.signalList[1].scale, 100.0);
    QCOMPARE(config.signalList[2].scale, 1.0);
    // 状态码只归档不绘图，对应 waveformChannelCount=5 < sampleChannelCount=6。
    QVERIFY(config.signalList[4].visible);
    QVERIFY(!config.signalList[5].visible);
    for (const auto &signal : config.signalList)
        QVERIFY(signal.recorded);
}

void TestProjectConfig::legacyDefaultMatchesOldChartLayout()
{
    const auto config = ProjectConfig::legacyDefault();
    QCOMPARE(config.charts.size(), 3);
    // plotGraphCounts{2,2,1}
    QCOMPARE(config.charts[0].curveCount(), 2);
    QCOMPARE(config.charts[1].curveCount(), 2);
    QCOMPARE(config.charts[2].curveCount(), 1);
    // wavepanel.h 的 m_fixedY{{{0,20},{0,3000},{0,100}}
    QCOMPARE(config.charts[0].yMin, 0.0);
    QCOMPARE(config.charts[0].yMax, 20.0);
    QCOMPARE(config.charts[1].yMax, 3000.0);
    QCOMPARE(config.charts[2].yMax, 100.0);
    for (const auto &chart : config.charts)
    {
        QVERIFY(!chart.autoY); // 旧版三张图都是固定量程
        for (const auto &id : chart.signalIds)
            QVERIFY(config.signal(id) != nullptr);
    }
}

void TestProjectConfig::archiveKeysMatchLegacyExportColumns()
{
    const auto config = ProjectConfig::legacyDefault();
    QCOMPARE(config.archiveKeys(), legacyExportKeys);
    QCOMPARE(config.recordedSignals().size(), legacyExportKeys.size());
    // 列号必须和旧 v2 会话文件的通道下标一致。
    QCOMPARE(config.archiveChannel(QStringLiteral("sig-crush")), 0);
    QCOMPARE(config.archiveChannel(QStringLiteral("sig-actuator-state")), 5);
    QCOMPARE(config.archiveChannel(QStringLiteral("不存在")), -1);
}

void TestProjectConfig::jsonRoundTrip()
{
    auto config = ProjectConfig::legacyDefault();
    SignalDefinition added;
    added.name = QStringLiteral("含杂率");
    added.unit = QStringLiteral("%");
    added.key = QStringLiteral("impurity_from_tpdo");
    added.source = SignalSource::CanopenTpdo;
    added.address = SignalAddress{0x05, 0, 0x2000, 0x00, 0, 32};
    added.dataType = 0x0008; // REAL32
    added.scale = 100.0;
    added.bias = 0.5;
    added.decimals = 3;
    added.color = QStringLiteral("#FF8800");
    added.valueMap = {{0, QStringLiteral("待机"), QStringLiteral("#888888")},
                      {1, QStringLiteral("运行"), QString()}};
    const auto addedId = config.addSignal(added);

    ChartDefinition chart;
    chart.id = config.createId(QStringLiteral("chart"));
    chart.title = QStringLiteral("品质对比");
    chart.signalIds = {addedId, QStringLiteral("sig-impurity")};
    chart.autoY = true;
    config.charts.append(chart);

    CommandDefinition command;
    command.id = config.createId(QStringLiteral("cmd"));
    command.label = QStringLiteral("设目标转速 150");
    command.kind = CommandKind::SdoWrite;
    command.node = 0x05;
    command.index = 0x6041;
    command.subindex = 0;
    command.valueText = QStringLiteral("150");
    config.commands.append(command);

    QString error;
    const auto restored = ProjectConfig::fromJson(
        QJsonDocument::fromJson(config.toJsonBytes()).object(), error);
    QVERIFY2(error.isEmpty(), qPrintable(error));

    QCOMPARE(restored.name, config.name);
    QCOMPARE(restored.signalList.size(), config.signalList.size());
    QCOMPARE(restored.charts.size(), config.charts.size());
    QCOMPARE(restored.commands.size(), config.commands.size());

    const auto *signal = restored.signal(addedId);
    QVERIFY(signal != nullptr);
    QCOMPARE(signal->name, added.name);
    QCOMPARE(signal->unit, added.unit);
    QCOMPARE(signal->key, added.key);
    QCOMPARE(signal->source, SignalSource::CanopenTpdo);
    QCOMPARE(int(signal->address.node), 0x05);
    QCOMPARE(signal->address.pdo, 0);
    QCOMPARE(int(signal->address.index), 0x2000);
    QCOMPARE(int(signal->address.subindex), 0);
    QCOMPARE(signal->address.offset, 0);
    QCOMPARE(signal->address.bits, 32);
    QCOMPARE(int(signal->dataType), 0x0008);
    QCOMPARE(signal->scale, 100.0);
    QCOMPARE(signal->bias, 0.5);
    QCOMPARE(signal->decimals, 3);
    QCOMPARE(signal->color, added.color);
    QCOMPARE(signal->valueMap.size(), 2);
    QCOMPARE(signal->valueMap[0].text, QStringLiteral("待机"));
    QCOMPARE(signal->valueMap[0].color, QStringLiteral("#888888"));
    QVERIFY(signal->valueMap[1].color.isEmpty());

    const auto &restoredCommand = restored.commands.last();
    QCOMPARE(restoredCommand.kind, CommandKind::SdoWrite);
    QCOMPARE(int(restoredCommand.node), 0x05);
    QCOMPARE(int(restoredCommand.index), 0x6041);
    QCOMPARE(restoredCommand.valueText, QStringLiteral("150"));
    // 0x6041 不在通信参数区，不需要强制确认。
    QVERIFY(!restoredCommand.requireConfirm);
    QVERIFY(restored.validate(error));
}

void TestProjectConfig::hexFieldsAcceptMultipleForms()
{
    const auto makeJson = [](const QJsonValue &index)
    {
        return QJsonObject{
            {QStringLiteral("format"), ProjectConfig::currentFormat},
            {QStringLiteral("signals"), QJsonArray{QJsonObject{
                 {QStringLiteral("id"), QStringLiteral("sig-1")},
                 {QStringLiteral("name"), QStringLiteral("测试")},
                 {QStringLiteral("source"), QStringLiteral("canopenTpdo")},
                 {QStringLiteral("address"), QJsonObject{{QStringLiteral("index"), index},
                                                          {QStringLiteral("bits"), 32}}},
             }}},
        };
    };
    for (const QJsonValue &form : {QJsonValue(QStringLiteral("0x2000")), QJsonValue(QStringLiteral("2000")),
                                   QJsonValue(QStringLiteral("0X2000")), QJsonValue(8192.0)})
    {
        QString error;
        const auto config = ProjectConfig::fromJson(makeJson(form), error);
        QVERIFY2(error.isEmpty(), qPrintable(error));
        QCOMPARE(config.signalList.size(), 1);
        QCOMPARE(int(config.signalList[0].address.index), 0x2000);
    }
    // subindex 写成 "0x00" 也要能读，配置文件里两种写法都常见。
    QString error;
    const auto config = ProjectConfig::fromJson(makeJson(QStringLiteral("0x2000")), error);
    QVERIFY(error.isEmpty());
    QCOMPARE(signalAddressText(config.signalList[0].address), QStringLiteral("0x2000:00"));
}

void TestProjectConfig::destructiveCommandAlwaysRequiresConfirm()
{
    const QJsonObject root{
        {QStringLiteral("format"), ProjectConfig::currentFormat},
        {QStringLiteral("commands"), QJsonArray{
             // 配置文件显式写 false，也不允许关掉 NMT 复位的确认。
             QJsonObject{{QStringLiteral("id"), QStringLiteral("cmd-1")},
                         {QStringLiteral("label"), QStringLiteral("复位节点")},
                         {QStringLiteral("kind"), QStringLiteral("nmt")},
                         {QStringLiteral("nmtCommand"), 129},
                         {QStringLiteral("requireConfirm"), false}},
             QJsonObject{{QStringLiteral("id"), QStringLiteral("cmd-2")},
                         {QStringLiteral("label"), QStringLiteral("改 PDO 通信参数")},
                         {QStringLiteral("kind"), QStringLiteral("sdoWrite")},
                         {QStringLiteral("index"), QStringLiteral("0x1800")},
                         {QStringLiteral("subindex"), 1},
                         {QStringLiteral("valueText"), QStringLiteral("0x185")}},
             QJsonObject{{QStringLiteral("id"), QStringLiteral("cmd-3")},
                         {QStringLiteral("label"), QStringLiteral("读设备类型")},
                         {QStringLiteral("kind"), QStringLiteral("sdoRead")},
                         {QStringLiteral("index"), QStringLiteral("0x1000")}},
         }},
    };
    QString error;
    const auto config = ProjectConfig::fromJson(root, error);
    QVERIFY2(error.isEmpty(), qPrintable(error));
    QCOMPARE(config.commands.size(), 3);
    QVERIFY(config.commands[0].requireConfirm);  // NMT
    QVERIFY(config.commands[1].requireConfirm);  // 0x1800 属通信参数区
    QVERIFY(!config.commands[2].requireConfirm); // 只读 SDO
}

void TestProjectConfig::pruneRemovesDanglingReferences()
{
    auto config = ProjectConfig::legacyDefault();
    config.charts[0].signalIds.append(QStringLiteral("已删除的信号"));
    StatusCardDefinition card;
    card.id = QStringLiteral("card-dangling");
    card.signalId = QStringLiteral("已删除的信号");
    config.cards.append(card);

    QString error;
    QVERIFY(!config.validate(error));
    QVERIFY(error.contains(QStringLiteral("已删除的信号")));

    QCOMPARE(config.prune(), 2);
    QVERIFY(config.validate(error));
    QVERIFY(!config.charts[0].signalIds.contains(QStringLiteral("已删除的信号")));
    QVERIFY(config.signal(QStringLiteral("card-dangling")) == nullptr);
    for (const auto &candidate : config.cards)
        QVERIFY(candidate.signalId != QStringLiteral("已删除的信号"));
}

void TestProjectConfig::validateRejectsDuplicateIds()
{
    auto config = ProjectConfig::legacyDefault();
    config.signalList.append(config.signalList[0]); // 复制一份相同 id
    QString error;
    QVERIFY(!config.validate(error));
    QVERIFY(error.contains(QStringLiteral("重复")));

    // CANopen 来源但地址无效，同样要拦下来。
    auto broken = ProjectConfig::legacyDefault();
    SignalDefinition invalid;
    invalid.id = QStringLiteral("sig-bad");
    invalid.source = SignalSource::CanopenTpdo; // index/bits 全 0
    broken.signalList.append(invalid);
    QVERIFY(!broken.validate(error));
    QVERIFY(error.contains(QStringLiteral("地址无效")));
}

void TestProjectConfig::unrecordedSignalCannotBeCharted()
{
    auto config = ProjectConfig::legacyDefault();
    // 未归档的信号没有通道号，publish() 送不到它，曲线会永远空白。
    // 这种配置必须在 validate 阶段就报错，而不是加载后静默显示 "--"。
    config.signal(QStringLiteral("sig-crush"))->recorded = false;
    QString error;
    QVERIFY(!config.validate(error));
    QVERIFY(error.contains(QStringLiteral("未开启归档")));
    QVERIFY(error.contains(QStringLiteral("破碎率")));

    // 状态卡同样受限。
    auto cardConfig = ProjectConfig::legacyDefault();
    cardConfig.signal(QStringLiteral("sig-rpm"))->recorded = false;
    cardConfig.charts[1].signalIds.removeAll(QStringLiteral("sig-rpm")); // 只留下卡片引用
    QVERIFY(!cardConfig.validate(error));
    QVERIFY(error.contains(QStringLiteral("状态卡")));

    // 加载路径走 prune()：直接摘掉用不了的引用，保证打开工程后界面自洽。
    auto pruned = ProjectConfig::legacyDefault();
    pruned.signal(QStringLiteral("sig-crush"))->recorded = false;
    QCOMPARE(pruned.prune(), 3); // 曲线 1 条 + 当前值卡 + 平均值卡
    QVERIFY(pruned.validate(error));
    QCOMPARE(pruned.charts[0].curveCount(), 1);
    QCOMPARE(pruned.archiveKeys().size(), 5);
}

void TestProjectConfig::removeSignalCascades()
{
    auto config = ProjectConfig::legacyDefault();
    QVERIFY(config.removeSignal(QStringLiteral("sig-impurity")));
    QVERIFY(config.signal(QStringLiteral("sig-impurity")) == nullptr);
    // 曲线和状态卡里的引用一并清掉，不留悬空。
    QVERIFY(!config.charts[0].signalIds.contains(QStringLiteral("sig-impurity")));
    QCOMPARE(config.charts[0].curveCount(), 1);
    for (const auto &card : config.cards)
        QVERIFY(card.signalId != QStringLiteral("sig-impurity"));
    QString error;
    QVERIFY(config.validate(error));
    // 归档列顺序前移，含杂率之后的列号全部变化。
    QCOMPARE(config.archiveChannel(QStringLiteral("sig-rpm")), 1);
    QVERIFY(!config.removeSignal(QStringLiteral("sig-impurity")));
}

void TestProjectConfig::createIdIsUnique()
{
    auto config = ProjectConfig::legacyDefault();
    const auto first = config.createId(QStringLiteral("cmd"));
    QVERIFY(!first.isEmpty());
    for (const auto &command : config.commands)
        QVERIFY(command.id != first);

    SignalDefinition signal;
    signal.name = QStringLiteral("新信号");
    const auto id = config.addSignal(signal);
    QVERIFY(!id.isEmpty());
    QCOMPARE(config.signal(id)->name, QStringLiteral("新信号"));
    // 再传一个已存在的 id 时不能覆盖原信号，必须换新 id。
    SignalDefinition clash;
    clash.id = id;
    clash.name = QStringLiteral("撞名信号");
    const auto renamed = config.addSignal(clash);
    QVERIFY(renamed != id);
    QCOMPARE(config.signal(id)->name, QStringLiteral("新信号"));
    QCOMPARE(config.signal(renamed)->name, QStringLiteral("撞名信号"));
    QVERIFY(config.createId(QStringLiteral("sig")) != renamed);
}

void TestProjectConfig::valueMapFormatsStatusText()
{
    const auto config = ProjectConfig::legacyDefault();
    const auto *state = config.signal(QStringLiteral("sig-actuator-state"));
    QVERIFY(state != nullptr);
    QCOMPARE(state->formatValue(0), QStringLiteral("未知"));
    QCOMPARE(state->formatValue(2), QStringLiteral("伸出中"));
    QCOMPARE(state->formatValue(6), QStringLiteral("故障"));
    QCOMPARE(state->mappedColorName(6), QStringLiteral("#E5484D"));
    QCOMPARE(state->mappedColorName(2), QStringLiteral("#3E63DD"));
    QVERIFY(state->mappedColorName(0).isEmpty()); // 「未知」没配颜色，交给主题
    // float 换算带来的微小误差要落到最近的码值上。
    QCOMPARE(state->formatValue(5.9999999), QStringLiteral("故障"));
    QCOMPARE(state->formatValue(1.4), QStringLiteral("已停止"));
    QVERIFY(state->formatValue(qQNaN()).contains(QStringLiteral("--")));
    QVERIFY(state->formatWithUnit(6) == QStringLiteral("故障")); // 文字状态不带单位

    const auto *crush = config.signal(QStringLiteral("sig-crush"));
    QCOMPARE(crush->formatValue(2.5), QStringLiteral("2.50")); // decimals=2
    QCOMPARE(crush->formatWithUnit(2.5), QStringLiteral("2.50 %"));
    QCOMPARE(crush->legend(), QStringLiteral("破碎率（%）"));
    QVERIFY(crush->mappedColorName(1).isEmpty()); // 没有 valueMap
}

void TestProjectConfig::scaleRoundTrip()
{
    SignalDefinition signal;
    signal.scale = 100.0;
    signal.bias = 0.5;
    QCOMPARE(signal.applyScale(0.021), 2.6);
    QCOMPARE(signal.removeScale(2.6), 0.021);
    // scale 为 0 时不能产生 inf/nan，写 RPDO 会拿到 0。
    SignalDefinition zero;
    zero.scale = 0.0;
    QCOMPARE(zero.removeScale(123.0), 0.0);
    QVERIFY(qIsFinite(zero.removeScale(123.0)));
}

void TestProjectConfig::saveAndLoadFile()
{
    QTemporaryDir dir;
    QVERIFY(dir.isValid());
    const auto path = dir.filePath(QStringLiteral("工作台.json"));
    auto config = ProjectConfig::legacyDefault();
    config.name = QStringLiteral("新项目");
    QString error;
    QVERIFY2(config.save(path, error), qPrintable(error));

    const auto loaded = ProjectConfig::load(path, error);
    QVERIFY2(error.isEmpty(), qPrintable(error));
    QCOMPARE(loaded.name, QStringLiteral("新项目"));
    QCOMPARE(loaded.archiveKeys(), legacyExportKeys);
    QCOMPARE(loaded.toJsonBytes(), config.toJsonBytes());

    // 失败时置 error 并返回空配置，调用方靠 error.isEmpty() 判断成败，
    // 不能拿空配置当成功用（否则界面会变成一片空白还以为工程正常）。
    error.clear();
    const auto missing = ProjectConfig::load(dir.filePath(QStringLiteral("没有这个文件.json")), error);
    QVERIFY(!error.isEmpty());
    QVERIFY(missing.signalList.isEmpty());

    QTemporaryFile broken;
    QVERIFY(broken.open());
    broken.write("{ 这不是 JSON");
    broken.close();
    error.clear();
    const auto brokenConfig = ProjectConfig::load(broken.fileName(), error);
    QVERIFY(error.contains(QStringLiteral("JSON")));
    QVERIFY(brokenConfig.signalList.isEmpty());

    // 未来版本不允许被旧程序悄悄当成当前版本读进来。
    QTemporaryFile future;
    QVERIFY(future.open());
    future.write(QJsonDocument(QJsonObject{{QStringLiteral("format"), ProjectConfig::currentFormat + 1}})
                     .toJson());
    future.close();
    error.clear();
    const auto futureConfig = ProjectConfig::load(future.fileName(), error);
    QVERIFY(error.contains(QStringLiteral("不受支持")));
    QVERIFY(futureConfig.signalList.isEmpty());
}

QTEST_GUILESS_MAIN(TestProjectConfig)
#include "test_projectconfig.moc"
