#include "canopen/canopenclient.h"
#include "canopen/canopencommanddeck.h"
#include "canopen/canopensdopanel.h"
#include "mainwindow.h"
#include "project/projectcontext.h"

#include <QAbstractButton>
#include <QLabel>
#include <QPushButton>
#include <QTabWidget>
#include <QWidget>
#include <QtTest>

// 快捷指令台测试。
//
// 守的是「界面由配置生成」这条主线：按钮数量、标签、可用状态都必须跟着
// 工程配置走，代码里不能有任何写死的指令。加载 examples/ 里的示例工程
// 后按钮应当整体换掉——这就是接新项目不改代码的验收标准。
class TestCommandDeck : public QObject
{
    Q_OBJECT

private slots:
    void buttonsComeFromProjectConfig();
    void buttonsRebuildOnConfigChange();
    void loadingExampleProjectReplacesButtons();
    void buttonsDisabledWithoutBus();
    void mainWindowExposesCommandDeckTab();

private:
    static QList<QPushButton *> deckButtons(QWidget *scope)
    {
        QList<QPushButton *> buttons;
        for (auto *button : scope->findChildren<QPushButton *>())
            if (button->objectName().startsWith(QStringLiteral("commandDeckButton_")))
                buttons.append(button);
        return buttons;
    }
};

void TestCommandDeck::buttonsComeFromProjectConfig()
{
    ProjectContext context; // 默认工程：5 个 NMT + 读设备类型 + 3 个 SYNC = 9 条
    QCOMPARE(int(context.config().commands.size()), 9);

    CanopenClient client([](quint16, const QByteArray &) { return QString(); });
    CanopenSdoPanel dictionary(&client, 0x05, nullptr);
    CanopenCommandDeck deck(&client, &dictionary, &context, nullptr);

    const auto buttons = deckButtons(&deck);
    QCOMPARE(buttons.size(), 9);
    // 标签逐字来自配置，不是代码里写死的。
    QStringList labels;
    for (const auto *button : buttons)
        labels.append(button->text());
    QVERIFY(labels.contains(QStringLiteral("读设备类型 0x1000")));
    QVERIFY(labels.contains(QStringLiteral("复位通信")));
    QVERIFY(labels.contains(QStringLiteral("发送单次 SYNC")));

    const auto *summary = deck.findChild<QLabel *>("commandDeckSummary");
    QVERIFY(summary != nullptr);
    QVERIFY(summary->text().contains(QStringLiteral("9 个指令")));
    QVERIFY(summary->text().contains(QStringLiteral("5 个需确认"))); // 5 个 NMT 是破坏性的
}

void TestCommandDeck::buttonsRebuildOnConfigChange()
{
    ProjectContext context;
    CanopenClient client([](quint16, const QByteArray &) { return QString(); });
    CanopenSdoPanel dictionary(&client, 0x05, nullptr);
    CanopenCommandDeck deck(&client, &dictionary, &context, nullptr);
    QCOMPARE(deckButtons(&deck).size(), 9);

    QString error;
    // 删掉一条，按钮必须立刻少一个。
    QVERIFY(context.mutate([](ProjectConfig &config) { config.commands.removeAt(0); }, error));
    QVERIFY2(error.isEmpty(), qPrintable(error));
    QCOMPARE(deckButtons(&deck).size(), 8);

    // 加一条自定义指令，标签直接显示配置里的 label。
    QVERIFY(context.mutate(
        [](ProjectConfig &config)
        {
            CommandDefinition command;
            command.id = config.createId(QStringLiteral("cmd"));
            command.label = QStringLiteral("设目标转速 150");
            command.kind = CommandKind::SdoWrite;
            command.index = 0x6041;
            command.valueText = QStringLiteral("150");
            config.commands.append(command);
        },
        error));
    const auto buttons = deckButtons(&deck);
    QCOMPARE(buttons.size(), 9);
    bool found = false;
    for (const auto *button : buttons)
        found |= button->text() == QStringLiteral("设目标转速 150");
    QVERIFY(found);

    // 清空指令后要给出提示，而不是留一片空白让人以为坏了。
    QVERIFY(context.mutate([](ProjectConfig &config) { config.commands.clear(); }, error));
    QCOMPARE(deckButtons(&deck).size(), 0);
    QVERIFY(deck.findChild<QLabel *>("commandDeckSummary")->text().contains(QStringLiteral("0 个指令")));
}

void TestCommandDeck::loadingExampleProjectReplacesButtons()
{
    ProjectContext context;
    CanopenClient client([](quint16, const QByteArray &) { return QString(); });
    CanopenSdoPanel dictionary(&client, 0x05, nullptr);
    CanopenCommandDeck deck(&client, &dictionary, &context, nullptr);
    QCOMPARE(deckButtons(&deck).size(), 9);

    // 换成仓库里那份手写示例工程：6 条指令，整套按钮应当被替换。
    QString error;
    const auto path = QStringLiteral(EXAMPLE_DIR "/CANopen进料机组-示例.json");
    QVERIFY2(context.loadProject(path, error), qPrintable(error));
    const auto buttons = deckButtons(&deck);
    QCOMPARE(buttons.size(), 6);

    QStringList labels;
    for (const auto *button : buttons)
        labels.append(button->text());
    QVERIFY(labels.contains(QStringLiteral("读设备类型")));
    QVERIFY(labels.contains(QStringLiteral("设目标转速 150")));
    QVERIFY(labels.contains(QStringLiteral("周期 SYNC 100ms")));
    QVERIFY(!labels.contains(QStringLiteral("复位通信"))); // 默认工程的指令不该残留

    // 示例里只有「启动节点」是破坏性的，所以只有 1 个需确认。
    QVERIFY(deck.findChild<QLabel *>("commandDeckSummary")->text().contains(QStringLiteral("1 个需确认")));
    // 示例工程的状态卡用了 valueMap，顺带确认配置真的被读进来了。
    QCOMPARE(context.config().cards.size(), 4);
    QCOMPARE(context.channelCount(), 5);
}

void TestCommandDeck::buttonsDisabledWithoutBus()
{
    ProjectContext context;
    CanopenClient client([](quint16, const QByteArray &) { return QString(); });
    CanopenSdoPanel dictionary(&client, 0x05, nullptr);
    CanopenCommandDeck deck(&client, &dictionary, &context, nullptr);

    // 没连接 CAN 时 client 没有 stack，所有 CANopen 指令都不可点，
    // 提示语要告诉用户去「CAN 配置」连接，而不是静默灰掉。
    const auto buttons = deckButtons(&deck);
    QVERIFY(!buttons.isEmpty());
    for (const auto *button : buttons)
    {
        QVERIFY2(!button->isEnabled(), qPrintable(button->text()));
        QVERIFY(button->toolTip().contains(QStringLiteral("CAN 配置")));
    }
}

void TestCommandDeck::mainWindowExposesCommandDeckTab()
{
    // 端到端：主窗口里必须能找到快捷指令页，且按钮数与默认工程一致。
    MainWindow window;
    auto *deck = window.findChild<QWidget *>("canopenCommandDeck");
    QVERIFY2(deck != nullptr, "CANopen 控制台里找不到快捷指令页");
    QCOMPARE(deckButtons(deck).size(), 9);

    // 它应当作为一页挂在 CANopen 控制台的 QTabWidget 上。
    auto *tabs = deck->parentWidget() ? qobject_cast<QTabWidget *>(deck->parentWidget()->parentWidget())
                                      : nullptr;
    QVERIFY2(tabs != nullptr, "快捷指令页没有挂在标签页里");
    QVERIFY(tabs->tabText(tabs->indexOf(deck)) == QStringLiteral("快捷指令"));

    // 标题栏要带上工程名，让用户知道当前用的是哪套配置。
    QVERIFY(window.windowTitle().contains(QStringLiteral("破碎率 / 含杂率联调")));
}

QTEST_MAIN(TestCommandDeck)
#include "test_commanddeck.moc"
