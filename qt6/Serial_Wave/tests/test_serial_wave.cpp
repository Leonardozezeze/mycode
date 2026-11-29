#include <QtTest>
#include <QClipboard>
#include <QTemporaryDir>
#include <QSettings>
#include <QFile>
#include <QFileDialog>
#include <QJsonDocument>
#include <QJsonObject>
#include <QJsonArray>
#include <QLabel>
#include <QPushButton>
#include <QPlainTextEdit>
#include <QLineEdit>
#include <QDockWidget>
#include <QComboBox>
#include <QAction>
#include <QToolBar>
#include <QToolButton>
#include <QSplitter>
#include <QCheckBox>
#include <QMenu>
#include <QTableView>
#include <QTreeWidget>
#include <QTabBar>
#include <QTabWidget>
#include <QDialog>
#include <QDoubleSpinBox>
#include <QSpinBox>
#include <QDialogButtonBox>
#include <QTimer>
#include <QDir>
#include <QScopeGuard>
#include <QtEndian>
#include <algorithm>
#include <cstring>
#include <cmath>
#ifdef Q_OS_LINUX
#include <sys/resource.h>
#include <signal.h>
#include <fcntl.h>
#include <unistd.h>
#include <cstdlib>
#endif
#include "protocolparser.h"
#include "samplearchive.h"
#include "sessionevents.h"
#include "sessionio.h"
#include "sessioncleanup.h"
#include <QMessageBox>
#include <QProgressBar>
#include <QTableWidget>
#include "mainwindow.h"
#include "canopen/canopenclient.h"
#include "canopen/canopenobjectdictionary.h"
#include "canopen/canopenpdoeditorpanel.h"
#include "canopen/canopenrpdopanel.h"
#include "canopen/canopensdopanel.h"
#include "canopen/canopentpdotypes.h"
#include "canopen/canopenwavebinding.h"
#include "canpanel.h"
#include "serialpanel.h"
#include "wavepanel.h"
#include "statuspanel.h"
#include "recordingpanel.h"
#include "commandbar.h"
#include "uartterminal.h"
#include "shellcommanddialog.h"
#include "logpanel.h"
#include "qcustomplot.h"
#include "apptheme.h"

namespace
{
// 前两项为串口协议中的原始比例。
QByteArray frame(float crushRatio = 0.1f, float impurityRatio = 0.02f, float rpm = 1450, float target = 1500)
{
    QByteArray b(18, '\0');
    b[0] = char(0xff);
    b[17] = char(0xee);
    const float values[] = {crushRatio, impurityRatio, rpm, target};
    for (int i = 0; i < 4; ++i)
    {
        quint32 bits;
        std::memcpy(&bits, &values[i], 4);
        qToLittleEndian(bits, b.data() + 1 + i * 4);
    }
    return b;
}
void appendSample(WavePanel *wave, double crushRate = 10.0)
{
    TelemetrySample sample;
    sample.time = double(wave->sessionClock().nsecsElapsed()) / 1e9;
    sample.crushRate = crushRate;
    sample.impurityRate = 2.0;
    wave->addSample(sample);
}

QByteArray actuatorFrame(float position = 50, ActuatorState state = ActuatorState::Extending)
{
    auto packet = frame().left(17);
    packet[0] = char(0xfe);
    quint32 bits;
    std::memcpy(&bits, &position, 4);
    char bytes[4];
    qToLittleEndian(bits, bytes);
    packet.append(bytes, 4);
    packet.append(char(state));
    packet.append(char(0xee));
    return packet;
}
QString createTestSession(const QString &directory, const QString &name, int channels = 4)
{
    const QString path = QDir(directory).filePath(name + ".swave");
    SampleArchive archive(channels);
    if (!archive.create(path)) return {};
    const double values[] = {1, 2, 1400, 1500, 42.5, double(ActuatorState::Extending)};
    if (!archive.append(0, values) || !archive.flush()) return {};
    SessionEvents events;
    events.begin(path, archive.startedAt());
    if (!events.append(0, "note", name)) return {};
    return path;
}
bool hasText(QWidget *widget, const QString &text)
{
    for (auto *label : widget->findChildren<QLabel *>())
        if (label->text() == text)
            return true;
    return false;
}
} // namespace
class SerialWaveTests : public QObject
{
    Q_OBJECT
    QTemporaryDir m_dir;
private slots:
    void initTestCase()
    {
        QVERIFY(m_dir.isValid());
        QCoreApplication::setOrganizationName("SerialWaveTests");
        QCoreApplication::setApplicationName("SerialWaveTests");
        QSettings::setDefaultFormat(QSettings::IniFormat);
        QSettings::setPath(QSettings::IniFormat, QSettings::UserScope, m_dir.path());
        QSettings().setValue("recording/directory", m_dir.filePath("sessions"));
        applyAppTheme(*qApp);
    }
    void init()
    {
        QSettings settings;
        settings.setValue("command/hex", false);
        settings.setValue("command/terminator", 0);
        settings.setValue("command/keepInput", false);
        settings.remove("command/presets");
        settings.setValue("console/receiveMode", 0);
        settings.remove("console/terminal");
        settings.setValue("serial/autoReconnect", false);
        settings.remove("wave");
    }
    void canopenNodeHeartbeatAndSdoRead()
    {
        QList<QPair<quint16, QByteArray>> sent;
        CanopenClient client([&](quint16 id, const QByteArray &payload)
        {
            sent.append({id, payload});
            return QString{};
        });
        QSignalSpy state(&client, &CanopenClient::nodeStateChanged);
        QSignalSpy read(&client, &CanopenClient::readFinished);
        using State = CanopenClient::NodeState;
        QVERIFY(client.start(0x10, 100));
        QCOMPARE(state.takeFirst().at(0).value<State>(), State::Waiting);
        QVERIFY(sent.isEmpty());
        client.receiveFrame(0x711, QByteArray::fromHex("05"));
        client.receiveFrame(0x710, QByteArray::fromHex("ff"));
        QVERIFY(state.isEmpty());
        client.receiveFrame(0x710, QByteArray::fromHex("00"));
        QCOMPARE(state.takeFirst().at(0).value<State>(), State::BootUp);
        client.receiveFrame(0x710, QByteArray::fromHex("7f"));
        QCOMPARE(state.takeFirst().at(0).value<State>(), State::PreOperational);

        QVERIFY(client.readObject(0x1000, 0));
        QVERIFY(!client.readObject(0x1001, 0));
        QCOMPARE(sent.size(), 1);
        QCOMPARE(sent.first().first, quint16(0x610));
        QCOMPARE(sent.first().second, QByteArray::fromHex("4000100000000000"));
        client.receiveFrame(0x591, QByteArray::fromHex("4300100078563412"));
        client.receiveFrame(0x590, QByteArray::fromHex("4301100078563412"));
        QVERIFY(read.isEmpty());
        client.receiveFrame(0x590, QByteArray::fromHex("4300100078563412"));
        QCOMPARE(read.size(), 1);
        QCOMPARE(read.first().at(0).toByteArray(), QByteArray::fromHex("78563412"));
        QVERIFY(read.first().at(1).toString().isEmpty());

        QTRY_COMPARE_WITH_TIMEOUT(state.size(), 1, 1000);
        QCOMPARE(state.takeFirst().at(0).value<State>(), State::TimedOut);
        client.receiveFrame(0x710, QByteArray::fromHex("05"));
        QCOMPARE(state.takeFirst().at(0).value<State>(), State::Operational);
    }
    void canopenSdoReportsAbortTimeoutAndDisconnect()
    {
        QString sendError;
        CanopenClient client([&](quint16, const QByteArray &) { return sendError; });
        QSignalSpy read(&client, &CanopenClient::readFinished);
        QVERIFY(client.start(0x10));
        QVERIFY(client.readObject(0x1003, 0));
        client.receiveFrame(0x590, QByteArray::fromHex("8003100000000206"));
        QCOMPARE(read.size(), 1);
        QVERIFY(read.takeFirst().at(1).toString().contains("0x06020000"));

        sendError = QStringLiteral("test send error");
        QVERIFY(client.readObject(0x1000, 0));
        QCOMPARE(read.size(), 1);
        QVERIFY(read.takeFirst().at(1).toString().contains(sendError));
        sendError.clear();

        QVERIFY(client.readObject(0x1000, 0));
        QTRY_COMPARE_WITH_TIMEOUT(read.size(), 1, 2500);
        QVERIFY(read.takeFirst().at(1).toString().contains(QStringLiteral("超时")));
        QVERIFY(client.readObject(0x1000, 0));
        client.stop();
        QCOMPARE(read.size(), 1);
        QVERIFY(read.takeFirst().at(1).toString().contains(QStringLiteral("断开")));
        QVERIFY(!client.readObject(0x1000, 0));
        QVERIFY(client.start(0x11));
        QVERIFY(client.readObject(0x1000, 0));
        client.receiveFrame(0x591, QByteArray::fromHex("4300100000000000"));
        QCOMPARE(read.size(), 1);
        QVERIFY(read.takeFirst().at(1).toString().isEmpty());
    }
    void canopenWritesSdoAndReadsBack()
    {
        QList<QPair<quint16, QByteArray>> sent;
        CanopenClient client([&](quint16 id, const QByteArray &data)
        {
            sent.append({id, data});
            return QString{};
        });
        QSignalSpy writes(&client, &CanopenClient::writeFinished);
        QSignalSpy reads(&client, &CanopenClient::readFinished);
        QVERIFY(client.start(0x10));
        QVERIFY(!client.writeObject(0x1017, 0, {}));
        QVERIFY(!client.writeObject(0x1017, 0, QByteArray(5, char(0))));
        QVERIFY(sent.isEmpty());
        QVERIFY(client.writeObject(0x1017, 0, QByteArray::fromHex("F401")));
        QCOMPARE(sent.size(), 1);
        QCOMPARE(sent.first().first, quint16(0x610));
        QCOMPARE(sent.first().second, QByteArray::fromHex("2B171000F4010000"));
        QVERIFY(!client.readObject(0x1017, 0));
        client.receiveFrame(0x591, QByteArray::fromHex("6017100000000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("6017100100000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4B171000E8030000"));
        QVERIFY(writes.isEmpty());
        client.receiveFrame(0x590, QByteArray::fromHex("6017100000000000"));
        QCOMPARE(writes.size(), 1);
        QVERIFY(writes.takeFirst().first().toString().isEmpty());

        QVERIFY(client.readObject(0x1017, 0));
        client.receiveFrame(0x590, QByteArray::fromHex("6017100000000000"));
        QVERIFY(reads.isEmpty());
        const auto storedPeriod = sent.first().second.mid(4, 2);
        client.receiveFrame(0x590, QByteArray::fromHex("4B171000") + storedPeriod + QByteArray(2, char(0)));
        QCOMPARE(reads.size(), 1);
        QCOMPARE(reads.takeFirst().first().toByteArray(), QByteArray::fromHex("F401"));

        QVERIFY(client.writeObject(0x1001, 0, QByteArray::fromHex("01")));
        QCOMPARE(sent.last().second, QByteArray::fromHex("2F01100001000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("8001100002000106"));
        QCOMPARE(writes.size(), 1);
        const auto rejected = writes.takeFirst().first().toString();
        QVERIFY(rejected.contains(QStringLiteral("0x06010002")));
        QVERIFY(rejected.contains(QStringLiteral("对象只读")));

        QVERIFY(client.writeObject(0x2000, 0, QByteArray::fromHex("112233")));
        QCOMPARE(sent.last().second, QByteArray::fromHex("2700200011223300"));
        QTRY_COMPARE_WITH_TIMEOUT(writes.size(), 1, 2500);
        QVERIFY(writes.takeFirst().first().toString().contains(QStringLiteral("超时")));
        QVERIFY(client.writeObject(0x2000, 0, QByteArray::fromHex("11223344")));
        QCOMPARE(sent.last().second, QByteArray::fromHex("2300200011223344"));
        client.receiveFrame(0x710, QByteArray::fromHex("00"));
        QCOMPARE(writes.size(), 1);
        QVERIFY(writes.takeFirst().first().toString().contains(QStringLiteral("结果未知")));
        QVERIFY(client.canReadSdo());
    }
    void canopenDictionaryLoadsEdsAndDecodesTypes()
    {
        CanopenObjectDictionary dictionary;
        QVERIFY(dictionary.find(0x1000, 0)->readable());
        QVERIFY(!dictionary.find(0x1000, 0)->writable());
        QCOMPARE(dictionary.find(0x1017, 0)->formatValue(500, 16), QStringLiteral("500"));
        QString error;
        const QByteArray eds = "\xEF\xBB\xBF[2000]\r\nParameterName=Measurements\r\n"
                               "ObjectType=0x9\r\n[2000sub01]\r\nParameterName=Floating reading\r\n"
                               "DataType=0x0008 ; REAL32\r\nAccessType=RO\r\n"
                               "[2000SUB02]\r\nParameterName=Signed reading\r\n"
                               "DataType=0x0003\r\nAccessType=rw\r\n"
                               "[2001]\r\nParameterName=Switch\r\nDataType=0x0001\r\nAccessType=wo\r\n";
        QVERIFY(dictionary.loadEds(eds, error));
        const auto *floating = dictionary.find(0x2000, 1);
        const auto *signedValue = dictionary.find(0x2000, 2);
        const auto *switchValue = dictionary.find(0x2001, 0);
        QVERIFY(floating && signedValue && switchValue);
        QCOMPARE(floating->typeName(), QStringLiteral("REAL32"));
        QCOMPARE(floating->formatValue(0x3FC00000, 32), QStringLiteral("1.5"));
        QCOMPARE(floating->parseValue(QStringLiteral("1.5"), 32).value_or(0), quint64(0x3FC00000));
        QVERIFY(!floating->parseValue(QStringLiteral("nan"), 32));
        QVERIFY(floating->formatValue(0x3FC0, 16).isEmpty());
        QVERIFY(!floating->writable());
        QCOMPARE(signedValue->formatValue(0xFFFE, 16), QStringLiteral("-2"));
        QCOMPARE(signedValue->parseValue(QStringLiteral("-2"), 16).value_or(0), quint64(0xFFFE));
        QVERIFY(!signedValue->parseValue(QStringLiteral("32768"), 16));
        QVERIFY(signedValue->writable());
        QVERIFY(!switchValue->readable());
        QVERIFY(switchValue->writable());
        QCOMPARE(switchValue->formatValue(1, 1), QStringLiteral("true"));
        QCOMPARE(switchValue->parseValue(QStringLiteral("true"), 1).value_or(0), quint64(1));
        QVERIFY(!switchValue->parseValue(QStringLiteral("2"), 1));
        QCOMPARE(switchValue->formatValue(0, 8), QStringLiteral("false"));
        QVERIFY(!dictionary.loadEds("[DeviceInfo]\nProductName=Example", error));
        QVERIFY(!error.isEmpty());
        QVERIFY(dictionary.find(0x2000, 1));
        QVERIFY(dictionary.find(0x1017, 0));
    }
    void canopenDiscoversNodesAndRetargetsSdo()
    {
        QList<quint16> sent;
        CanopenClient client([&](quint16 id, const QByteArray &)
        {
            sent.append(id);
            return QString{};
        });
        using State = CanopenClient::NodeState;
        QVERIFY(client.start(0x10, 300));
        client.receiveFrame(0x700, QByteArray::fromHex("05"));
        client.receiveFrame(0x702, QByteArray::fromHex("ff"));
        client.receiveFrame(0x703, QByteArray::fromHex("0500"));
        QVERIFY(client.nodes().isEmpty());
        client.receiveFrame(0x701, QByteArray::fromHex("00"));
        client.receiveFrame(0x77F, QByteArray::fromHex("7f"));
        QCOMPARE(client.nodes().size(), 2);
        QCOMPARE(client.nodes().value(1).state, State::BootUp);
        QCOMPARE(client.nodes().value(127).state, State::PreOperational);
        QVERIFY(client.nodes().value(127).lastHeartbeat.isValid());
        QCOMPARE(client.nodeState(), State::Waiting);
        QVERIFY(sent.isEmpty());

        QVERIFY(client.selectNode(127));
        QCOMPARE(client.nodeState(), State::PreOperational);
        QVERIFY(client.readObject(0x1000, 0));
        QCOMPARE(sent.takeFirst(), quint16(0x67F));
        QVERIFY(!client.selectNode(1));
        client.receiveFrame(0x590, QByteArray::fromHex("4300100000000000"));
        QVERIFY(!client.canReadSdo());
        client.receiveFrame(0x5FF, QByteArray::fromHex("4300100000000000"));
        QVERIFY(client.canReadSdo());
        QTRY_COMPARE_WITH_TIMEOUT(client.nodes().value(1).state, State::TimedOut, 1000);
        QTRY_COMPARE_WITH_TIMEOUT(client.nodeState(), State::TimedOut, 1000);
        client.receiveFrame(0x77F, QByteArray::fromHex("05"));
        QCOMPARE(client.nodeState(), State::Operational);
        QCOMPARE(client.nodes().value(1).state, State::TimedOut);
        client.stop();
        QVERIFY(client.nodes().isEmpty());
    }
    void canopenSendsNmtAndWaitsForTargetState()
    {
        QList<QPair<quint16, QByteArray>> sent;
        QString sendError;
        CanopenClient client([&](quint16 id, const QByteArray &payload)
        {
            sent.append({id, payload});
            return sendError;
        });
        using Command = CanopenClient::NmtCommand;
        using State = CanopenClient::NodeState;
        QSignalSpy feedback(&client, &CanopenClient::nmtFeedback);
        QVERIFY(!client.sendNmt(Command::Start).isEmpty());
        QVERIFY(client.start(0x10));
        client.receiveFrame(0x710, QByteArray::fromHex("7f"));
        const auto verifyCommand = [&](Command command, const char *wire, const char *response)
        {
            QVERIFY(client.sendNmt(command).isEmpty());
            QCOMPARE(sent.size(), 1);
            QCOMPARE(sent.first().first, quint16(0));
            QCOMPARE(sent.takeFirst().second, QByteArray::fromHex(wire));
            QCOMPARE(feedback.size(), 1);
            QVERIFY(feedback.takeFirst().at(0).toString().contains(QStringLiteral("节点 0x10，等待")));
            QVERIFY(!client.canReadSdo());
            QVERIFY(!client.sendNmt(command).isEmpty());
            QVERIFY(!client.selectNode(0x11));
            client.receiveFrame(0x711, QByteArray::fromHex(response));
            QVERIFY(feedback.isEmpty());
            client.receiveFrame(0x710, QByteArray::fromHex(response));
            QCOMPARE(feedback.size(), 1);
            QVERIFY(feedback.takeFirst().at(0).toString().contains(QStringLiteral("已确认")));
            QVERIFY(client.canReadSdo());
        };
        verifyCommand(Command::Start, "0110", "05");
        QCOMPARE(client.nodeState(), State::Operational);
        verifyCommand(Command::Stop, "0210", "04");
        verifyCommand(Command::PreOperational, "8010", "7f");
        verifyCommand(Command::ResetNode, "8110", "00");
        verifyCommand(Command::ResetCommunication, "8210", "00");
        sendError = QStringLiteral("test error");
        QCOMPARE(client.sendNmt(Command::Start), sendError);
        QVERIFY(feedback.isEmpty());
        QVERIFY(client.canReadSdo());
        sendError.clear();
        QVERIFY(client.sendNmt(Command::Start).isEmpty());
        QTRY_COMPARE_WITH_TIMEOUT(feedback.size(), 2, 4500);
        QVERIFY(feedback.constLast().at(0).toString().contains(QStringLiteral("超时")));
        QVERIFY(client.canReadSdo());
    }
    void canopenKeepsBoundedEmcyHistoryAcrossConnections()
    {
        CanopenClient client([](quint16, const QByteArray &) { return QString{}; });
        QVERIFY(client.start(0x10));
        client.receiveFrame(0x080, QByteArray::fromHex("3081112233445566"));
        client.receiveFrame(0x091, QByteArray::fromHex("308111"));
        QVERIFY(client.emergencies().isEmpty());
        client.receiveFrame(0x091, QByteArray::fromHex("3081112233445566"));
        QCOMPARE(client.emergencies().size(), 1);
        const auto first = client.emergencies().first();
        QCOMPARE(first.nodeId, quint8(17));
        QCOMPARE(first.code, quint16(0x8130));
        QCOMPARE(first.errorRegister, quint8(0x11));
        QCOMPARE(first.manufacturerData, QByteArray::fromHex("2233445566"));
        QVERIFY(first.receivedAt.isValid());
        for (int i = 0; i < 500; ++i)
            client.receiveFrame(0x090, QByteArray::fromHex("0000000000000000"));
        QCOMPARE(client.emergencies().size(), 500);
        QCOMPARE(client.emergencies().first().code, quint16(0));
        client.stop();
        QCOMPARE(client.emergencies().size(), 500);
        client.clearEmergencies();
        QVERIFY(client.emergencies().isEmpty());
    }
    void canopenDiagnosticsShowsNodeHeartbeat()
    {
        MainWindow window;
        auto *action = window.findChild<QAction *>("canopenDiagnosticsAction");
        QVERIFY(action);
        action->trigger();
        auto *tabs = window.findChild<QTabBar *>("consoleTabs");
        QCOMPARE(tabs->tabText(tabs->currentIndex()), QStringLiteral("CANopen"));
        auto *page = window.findChild<QWidget *>("canopenConsolePage");
        QVERIFY(page);
        QVERIFY(!page->isHidden());
        QVERIFY(!window.findChild<CanPanel *>("consoleCanPanel"));
        QVERIFY(!window.findChild<QLineEdit *>("canCommandNumber"));
        auto *config = window.findChild<QTabWidget *>("communicationConfigTabs");
        QVERIFY(config);
        QCOMPARE(config->tabText(0), QStringLiteral("CAN 配置"));
        auto *bus = window.findChild<CanPanel *>("canConfigPanel");
        QCOMPARE(window.findChildren<CanPanel *>().size(), 1);
        QVERIFY(!page->findChild<QLineEdit *>("canInterface"));
        auto *state = page->findChild<QLabel *>("canopenNodeState");
        auto *read = page->findChild<QPushButton *>("canopenRead");
        auto *nodeInput = page->findChild<QSpinBox *>("canopenTargetNode");
        QVERIFY(bus && state && read);
        QVERIFY(nodeInput);
        QCOMPARE(nodeInput->text(), QStringLiteral("0x10"));
        auto *nodeEditor = nodeInput->findChild<QLineEdit *>();
        QVERIFY(nodeEditor);
        nodeEditor->setText(QStringLiteral("0x0a"));
        nodeInput->interpretText();
        QCOMPARE(nodeInput->value(), 10);
        QCOMPARE(nodeInput->text(), QStringLiteral("0x0A"));
        nodeInput->setValue(0x10);
        auto *scan = page->findChild<QPushButton *>("canopenReadPdo");
        QVERIFY(scan && !scan->isEnabled());
        auto *scanRpdo = page->findChild<QPushButton *>("canopenReadRpdo");
        auto *sync = page->findChild<QPushButton *>("canopenSendSync");
        auto *sendRpdo = page->findChild<QPushButton *>("canopenSendRpdo");
        QVERIFY(scanRpdo && sync && sendRpdo);
        QVERIFY(!scanRpdo->isEnabled());
        QVERIFY(!sync->isEnabled());
        auto *nmt = page->findChild<QPushButton *>("canopenSendNmt");
        auto *nodes = page->findChild<QTableWidget *>("canopenNodes");
        auto *emcy = page->findChild<QTableWidget *>("canopenEmcyHistory");
        QVERIFY(nmt && nodes && emcy);
        QVERIFY(!nmt->isEnabled());
        auto *pdoTable = page->findChild<QTableWidget *>("canopenPdoTable");
        auto *pdoType = page->findChild<QComboBox *>("canopenTpdoFieldType");
        QVERIFY(pdoTable && pdoType);
        QCOMPARE(pdoTable->horizontalHeaderItem(4)->text(), QStringLiteral("类型"));
        QVERIFY(!pdoType->isEnabled());
        QVERIFY(!bus->findChild<QComboBox *>("canProtocol"));
        QVERIFY(!read->isEnabled());
        auto *wave = window.findChild<WavePanel *>();
        QVERIFY(!wave->isRecording());
        bus->connectionChanged(true);
        QCOMPARE(tabs->tabText(tabs->currentIndex()), QStringLiteral("CANopen · 在线"));
        bus->frameReceived(0x710, QByteArray::fromHex("05"));
        QVERIFY(!wave->isRecording());
        QCOMPARE(wave->sampleCount(), 0);
        QCOMPARE(state->text(), QStringLiteral("在线 · 运行"));
        QVERIFY(read->isEnabled());
        QVERIFY(scan->isEnabled());
        QVERIFY(scanRpdo->isEnabled());
        QVERIFY(sync->isEnabled());
        QVERIFY(!sendRpdo->isEnabled());
        QVERIFY(nmt->isEnabled());
        auto *search = page->findChild<QLineEdit *>("canopenObjectSearch");
        auto *objects = page->findChild<QTreeWidget *>("canopenObjectTree");
        auto *write = page->findChild<QPushButton *>("canopenWrite");
        auto *writeData = page->findChild<QLineEdit *>("canopenSdoWriteData");
        QVERIFY(search && objects && write && writeData);
        QVERIFY(!write->isEnabled());
        QVERIFY(!writeData->isEnabled());
        search->setText("1017:00");
        QCOMPARE(objects->topLevelItemCount(), 1);
        objects->setCurrentItem(objects->topLevelItem(0)->child(0));
        QVERIFY(writeData->isEnabled());
        writeData->setText("F4");
        QVERIFY(!write->isEnabled());
        writeData->setText("F4 01");
        QVERIFY(write->isEnabled());
        bus->frameReceived(0x711, QByteArray::fromHex("7f"));
        QTRY_COMPARE(nodes->rowCount(), 2);
        QCOMPARE(nodes->item(1, 0)->text(), QStringLiteral("0x11"));
        QVERIFY(QMetaObject::invokeMethod(nodes, "cellClicked", Q_ARG(int, 1), Q_ARG(int, 0)));
        QCOMPARE(nodeInput->value(), 0x11);
        QCOMPARE(state->text(), QStringLiteral("在线 · 预运行"));
        bus->frameReceived(0x091, QByteArray::fromHex("3081112233445566"));
        QCOMPARE(emcy->rowCount(), 1);
        QCOMPARE(emcy->item(0, 1)->text(), QStringLiteral("0x11"));
        QCOMPARE(emcy->item(0, 2)->text(), QStringLiteral("0x8130"));
        window.findChild<QAction *>("searchLogAction")->trigger();
        QCOMPARE(tabs->tabText(tabs->currentIndex()), QStringLiteral("UART"));
        QVERIFY(page->isHidden());
        action->trigger();
        QCOMPARE(state->text(), QStringLiteral("在线 · 预运行"));
        bus->connectionChanged(false);
        QCOMPARE(state->text(), QStringLiteral("请在 CAN 配置中连接"));
        QVERIFY(!read->isEnabled());
        QVERIFY(!scan->isEnabled());
        QVERIFY(!scanRpdo->isEnabled());
        QVERIFY(!sync->isEnabled());
        QVERIFY(!nmt->isEnabled());
        QCOMPARE(nodes->rowCount(), 0);
        QCOMPARE(emcy->rowCount(), 1);
    }
    void canopenReadsPdoMappingsAndExtractsMappedBits()
    {
        QList<QByteArray> requests;
        QByteArray nmtRequest;
        CanopenClient client([&](quint16 id, const QByteArray &data)
        {
            if (id == 0)
            {
                nmtRequest = data;
                return QString{};
            }
            if (id != 0x610)
                return QStringLiteral("Unexpected CAN ID");
            requests.append(data);
            return QString{};
        });
        QSignalSpy changed(&client, &CanopenClient::pdoMappingsChanged);
        QVERIFY(client.start(0x10));
        QVERIFY(client.readPdoMappings());
        QVERIFY(!client.canReadSdo());
        QVERIFY(!client.readObject(0x1000, 0));
        QCOMPARE(requests.takeFirst(), QByteArray::fromHex("4000180100000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4300180195000040"));
        QCOMPARE(requests.takeFirst(), QByteArray::fromHex("40001A0000000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4F001A0002000000"));
        QCOMPARE(requests.takeFirst(), QByteArray::fromHex("40001A0100000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("43001A0103010120"));
        QCOMPARE(requests.takeFirst(), QByteArray::fromHex("40001A0200000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("43001A023D020120"));
        QCOMPARE(requests.takeFirst(), QByteArray::fromHex("4000180200000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4F001802FE000000"));
        QCOMPARE(requests.takeFirst(), QByteArray::fromHex("4000180500000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4B00180564000000"));
        QCOMPARE(requests.takeFirst(), QByteArray::fromHex("4001180100000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4301180190020080"));
        for (quint16 index = 0x1802; index < 0x19FF; ++index)
        {
            QCOMPARE(requests.size(), 1);
            auto missing = requests.takeFirst();
            QCOMPARE(qFromLittleEndian<quint16>(missing.constData() + 1), index);
            QCOMPARE(quint8(missing[3]), quint8(1));
            missing[0] = char(0x80);
            qToLittleEndian<quint32>(0x06020000, missing.data() + 4);
            client.receiveFrame(0x590, missing);
        }
        QCOMPARE(requests.takeFirst(), QByteArray::fromHex("40FF190100000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("43FF190131040040"));
        QCOMPARE(requests.takeFirst(), QByteArray::fromHex("40FF1B0000000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4FFF1B0001000000"));
        QCOMPARE(requests.takeFirst(), QByteArray::fromHex("40FF1B0100000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("43FF1B0110000220"));
        QCOMPARE(requests.takeFirst(), QByteArray::fromHex("40FF190200000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4FFF1902FF000000"));
        QCOMPARE(requests.takeFirst(), QByteArray::fromHex("40FF190500000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("80FF190511000906"));
        QCOMPARE(changed.size(), 2);
        QVERIFY(client.canReadSdo());
        QVERIFY(!client.readingPdoMappings());
        QVERIFY(requests.isEmpty());
        QCOMPARE(client.pdos().keys(), (QList<int>{0, 1, 511}));

        const auto &pdo = client.pdos().constFind(0).value();
        QCOMPARE(pdo.cobId, quint16(0x095));
        QCOMPARE(pdo.transmissionType.value_or(0), quint8(254));
        QCOMPARE(pdo.eventTimerMs.value_or(0), quint16(100));
        QCOMPARE(pdo.fields.size(), 2);
        QCOMPARE(pdo.fields[0].index, quint16(0x2001));
        QCOMPARE(pdo.fields[1].subindex, quint8(2));
        QCOMPARE(pdo.fields[1].offset, 3);
        QVERIFY(client.pdos()[1].fields.isEmpty());
        QVERIFY(client.pdos()[1].status.contains(QStringLiteral("禁用")));
        QVERIFY(client.sendNmt(CanopenClient::NmtCommand::Start).isEmpty());
        QCOMPARE(nmtRequest, QByteArray::fromHex("0110"));
        client.receiveFrame(0x710, QByteArray::fromHex("05"));
        client.receiveFrame(0x095, QByteArray::fromHex("35"));
        client.receiveFrame(0x191, QByteArray::fromHex("35A2000000000000"));
        QCOMPARE(pdo.frameCount, quint64(0));
        client.receiveFrame(0x095, QByteArray::fromHex("35A2000000000000"));
        QCOMPARE(pdo.frameCount, quint64(1));
        QVERIFY(client.emergencies().isEmpty());
        QCOMPARE(pdo.rawValue(pdo.fields[0]), quint64(0x5));
        QCOMPARE(pdo.rawValue(pdo.fields[1]), quint64(0x1446));
        client.receiveFrame(0x431, QByteArray::fromHex("BC0A"));
        const auto last = client.pdos().value(511);
        QCOMPARE(last.frameCount, quint64(1));
        QCOMPARE(last.rawValue(last.fields[0]), quint64(0xABC));
        client.receiveFrame(0x090, QByteArray::fromHex("3081112233445566"));
        QCOMPARE(client.emergencies().size(), 1);
        client.receiveFrame(0x710, QByteArray::fromHex("00"));
        QVERIFY(client.pdos().isEmpty());
    }
    void canopenRecordsBoundTpdoFieldsInOneSample()
    {
        const auto edsPath = m_dir.filePath("quality-test.eds");
        QFile eds(edsPath);
        QVERIFY(eds.open(QIODevice::WriteOnly));
        const QByteArray description =
            "[2000]\nParameterName=Impurity ratio\nDataType=0x0008\nAccessType=ro\n";
        QCOMPARE(eds.write(description), description.size());
        eds.close();

        CanopenClient client([](quint16, const QByteArray &) { return QString{}; });
        QVERIFY(client.start(0x10));
        CanopenSdoPanel dictionary(&client, 0x10, nullptr);
        auto *import = dictionary.findChild<QPushButton *>("canopenImportEds");
        QVERIFY(import);
        QTimer::singleShot(0, &dictionary, [&]
        {
            auto *modal = QApplication::activeModalWidget();
            if (auto *picker = qobject_cast<QFileDialog *>(modal))
            {
                picker->selectFile(edsPath);
                QMetaObject::invokeMethod(picker, "accept");
            }
            else if (modal)
                modal->close();
        });
        import->click();
        QVERIFY(dictionary.dictionary().find(0x2000, 0));
        QVERIFY(!dictionary.dictionary().find(0x2001, 0));

        WavePanel wave;
        CanopenTpdoTypes types(&dictionary);
        CanopenWaveBinding binding(&client, &types, &wave, 0x10, nullptr);
        StatusPanel status;
        status.setConnected(true);
        connect(&binding, &CanopenWaveBinding::sampleReceived, &status, &StatusPanel::updateTelemetry);
        connect(&binding, &CanopenWaveBinding::sourcesReset, &status, &StatusPanel::reset);
        auto *edit = binding.findChild<QPushButton *>("canopenBindWave");
        QVERIFY(edit);
        QVERIFY(!edit->isEnabled());
        QVERIFY(client.readPdoMappings(1));
        client.receiveFrame(0x590, QByteArray::fromHex("4300180190010040"));
        client.receiveFrame(0x590, QByteArray::fromHex("4F001A0002000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("43001A0120000020"));
        client.receiveFrame(0x590, QByteArray::fromHex("43001A0220000120"));
        client.receiveFrame(0x590, QByteArray::fromHex("4F001802FF000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4B00180514000000"));
        QVERIFY(edit->isEnabled());

        constexpr quint16 real32 = 0x0008;
        constexpr quint16 unsigned32 = 0x0007;
        constexpr quint16 real64 = 0x0011;
        const auto &pdo = client.pdos().constFind(0).value();
        const auto impurity = pdo.fields[0];
        const auto crush = pdo.fields[1];
        const auto payload = QByteArray::fromHex("0000003D0000803C");
        client.receiveFrame(0x190, payload);
        QVERIFY(types.object(crush).formatValue(pdo.rawValue(crush), crush.bits).isEmpty());
        QVERIFY(!types.setManualType(crush, real64));
        QVERIFY(types.setManualType(crush, real32));
        QCOMPARE(types.object(crush).formatValue(pdo.rawValue(crush), crush.bits), QStringLiteral("0.015625"));
        QVERIFY(types.setManualType(impurity, unsigned32));
        QCOMPARE(types.object(impurity).dataType, unsigned32);
        QCOMPARE(dictionary.dictionary().find(impurity.index, impurity.subindex)->dataType, real32);
        QVERIFY(types.setManualType(impurity, 0));
        QCOMPARE(types.object(impurity).dataType, real32);
        auto narrowCrush = crush;
        narrowCrush.bits = 16;
        QCOMPARE(types.manualType(narrowCrush), quint16(0));
        dictionary.setTargetNode(0x11);
        QCOMPARE(types.manualType(crush), quint16(0));
        dictionary.setTargetNode(0x10);
        QCOMPARE(types.manualType(crush), real32);

        bool selectedBoth = false;
        QTimer::singleShot(0, &binding, [&]
        {
            auto *dialog = binding.findChild<QDialog *>("canopenWaveBindingDialog");
            if (!dialog)
                return;
            auto *crush = dialog->findChild<QComboBox *>("canopenWaveSource0");
            auto *impurity = dialog->findChild<QComboBox *>("canopenWaveSource1");
            const int crushChoice = crush ? crush->findText("0x2001:00", Qt::MatchContains) : -1;
            const int impurityChoice = impurity ? impurity->findText("0x2000:00", Qt::MatchContains) : -1;
            if (crushChoice < 0 || impurityChoice < 0)
            {
                dialog->reject();
                return;
            }
            crush->setCurrentIndex(crushChoice);
            impurity->setCurrentIndex(impurityChoice);
            selectedBoth = true;
            dialog->accept();
        });
        edit->click();
        QVERIFY(selectedBoth);
        client.receiveFrame(0x190, payload);
        QVERIFY(hasText(&status, QStringLiteral("1.6 %")));
        QVERIFY(hasText(&status, QStringLiteral("3.1 %")));
        QCOMPARE(wave.sampleCount(), 0);
        wave.startRecording();
        QVERIFY(wave.isRecording());
        QVERIFY(hasText(&status, QStringLiteral("3.1 %")));
        QVERIFY(!edit->isEnabled());
        client.receiveFrame(0x191, payload);
        client.receiveFrame(0x190, payload.left(4));
        QCOMPARE(wave.sampleCount(), 0);
        client.receiveFrame(0x190, payload);
        QCOMPARE(wave.sampleCount(), 1);
        auto *plot = wave.findChild<QCustomPlot *>("qualityPlot");
        QVERIFY(plot);
        QCOMPARE(plot->graph(0)->dataCount(), 1);
        QCOMPARE(plot->graph(1)->dataCount(), 1);
        QVERIFY(wave.stopRecording());
        const auto view = readSessionView(wave.bufferFileName(), 0, 10, std::make_shared<std::atomic_bool>(false));
        QCOMPARE(view.points.size(), 1);
        QCOMPARE(view.points.first().values[0], 1.5625);
        QCOMPARE(view.points.first().values[1], 3.125);
        QVERIFY(qIsNaN(view.points.first().values[2]));
        client.receiveFrame(0x190, QByteArray::fromHex("0000403D0000003D"));
        status.refreshFreshness();
        QCOMPARE(wave.sampleCount(), 1);
        QVERIFY(hasText(&status, QStringLiteral("4.7 %")));
        QVERIFY(hasText(&status, QStringLiteral("3.6 %")));
        client.stop();
        QVERIFY(!hasText(&status, QStringLiteral("4.7 %")));
        QVERIFY(!hasText(&status, QStringLiteral("3.6 %")));
    }
    void canopenStopsTpdoDiscoveryOnTimeout()
    {
        QList<QByteArray> requests;
        CanopenClient client([&](quint16, const QByteArray &data)
        {
            requests.append(data);
            return QString{};
        });
        QVERIFY(client.start(0x10));
        QVERIFY(client.readPdoMappings());
        client.receiveFrame(0x590, QByteArray::fromHex("4300180190010040"));
        client.receiveFrame(0x590, QByteArray::fromHex("4F001A0001000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("43001A0110010220"));
        client.receiveFrame(0x590, QByteArray::fromHex("4F00180201000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("8000180511000906"));
        QCOMPARE(requests.constLast(), QByteArray::fromHex("4001180100000000"));
        client.receiveFrame(0x190, QByteArray::fromHex("1234"));

        QTRY_VERIFY_WITH_TIMEOUT(!client.readingPdoMappings(), 2000);
        QVERIFY(client.canReadSdo());
        QVERIFY(client.pdoReadError().contains(QStringLiteral("超时")));
        QCOMPARE(client.pdos().keys(), QList<int>{0});
        QCOMPARE(requests.constLast().mid(1, 3), QByteArray::fromHex("011801"));
        QCOMPARE(client.pdos().value(0).frameCount, quint64(1));
        client.receiveFrame(0x190, QByteArray::fromHex("5678"));
        QCOMPARE(client.pdos().value(0).frameCount, quint64(2));
    }
    void canopenSendsRpdoAndReceivesFeedbackAfterSync()
    {
        QList<QPair<quint16, QByteArray>> wire;
        CanopenClient client([&](quint16 id, const QByteArray &data)
        {
            wire.append({id, data});
            return QString{};
        });
        using Command = CanopenClient::NmtCommand;
        QVERIFY(!client.sendSync().isEmpty());
        QVERIFY(client.start(0x10));
        client.receiveFrame(0x710, QByteArray::fromHex("7F"));
        QVERIFY(client.readPdoMappings(1));
        client.receiveFrame(0x590, QByteArray::fromHex("4300180190010040"));
        client.receiveFrame(0x590, QByteArray::fromHex("4F001A0001000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("43001A0110010220"));
        client.receiveFrame(0x590, QByteArray::fromHex("4F00180201000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("8000180511000906"));
        QCOMPARE(client.pdos()[0].fields.size(), 1);
        QVERIFY(!client.pdos()[0].eventTimerMs);
        wire.clear();

        QVERIFY(client.readRpdoMappings(1));
        QCOMPARE(wire.constLast().second, QByteArray::fromHex("4000140100000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4300140110020000"));
        QCOMPARE(wire.constLast().second, QByteArray::fromHex("4000160000000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4F00160002000000"));
        QCOMPARE(wire.constLast().second, QByteArray::fromHex("4000160100000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4300160103010120"));
        client.receiveFrame(0x590, QByteArray::fromHex("430016020D020120"));
        QCOMPARE(wire.constLast().second, QByteArray::fromHex("4000140200000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4F00140201000000"));
        QCOMPARE(wire.constLast().second, QByteArray::fromHex("4000140500000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("8000140511000906"));
        QVERIFY(!client.readingRpdoMappings());
        QCOMPARE(client.rpdos()[0].cobId, quint16(0x210));
        QCOMPARE(client.rpdos()[0].transmissionType.value_or(0), quint8(1));
        QVERIFY(!client.rpdos()[0].eventTimerMs);
        QCOMPARE(client.rpdos()[0].packValues({5, 0x1446}), QByteArray::fromHex("35A2"));
        QCOMPARE(client.rpdos().keys(), QList<int>{0});
        QCOMPARE(client.pdos()[0].fields.size(), 1);
        QVERIFY(!client.sendRpdo(0, {5, 0x1446}).isEmpty());

        QVERIFY(client.sendNmt(Command::Start).isEmpty());
        client.receiveFrame(0x710, QByteArray::fromHex("05"));
        wire.clear();
        QVERIFY(!client.sendRpdo(0, {8, 0x1446}).isEmpty());
        QVERIFY(!client.sendRpdo(1, {5, 0x1446}).isEmpty());
        QVERIFY(wire.isEmpty());

        CanopenSdoPanel dictionary(&client, 0x10, nullptr);
        CanopenRpdoPanel panel(&client, &dictionary, nullptr);
        auto *fields = panel.findChild<QTableWidget *>("canopenRpdoFields");
        auto *preview = panel.findChild<QLabel *>("canopenRpdoPreview");
        auto *send = panel.findChild<QPushButton *>("canopenSendRpdo");
        auto *sync = panel.findChild<QPushButton *>("canopenSendSync");
        QVERIFY(fields && preview && send && sync);
        QCOMPARE(fields->rowCount(), 2);
        QVERIFY(!send->isEnabled());
        fields->item(0, 3)->setText("0x5");
        fields->item(1, 3)->setText("0x1446");
        QCOMPARE(preview->text(), QStringLiteral("0x210 [2] 35 A2"));
        QVERIFY(send->isEnabled());
        send->click();
        QCOMPARE(wire.size(), 1);
        const auto testValue = wire.first().second;
        QCOMPARE(wire.first().first, quint16(0x210));
        QCOMPARE(testValue, QByteArray::fromHex("35A2"));
        QCOMPARE(client.pdos()[0].frameCount, quint64(0));
        QVERIFY(sync->isEnabled());
        sync->click();
        QCOMPARE(wire.size(), 2);
        QCOMPARE(wire.last().first, quint16(0x080));
        QVERIFY(wire.last().second.isEmpty());
        client.receiveFrame(0x190, testValue); // simulated RPDO consumer echoes the applied value after SYNC
        QCOMPARE(client.pdos()[0].frameCount, quint64(1));
        QCOMPARE(client.pdos()[0].rawValue(client.pdos()[0].fields[0]), quint64(0xA235));
        QVERIFY(client.writeObject(0x1600, 0, QByteArray(1, '\0')));
        QVERIFY(client.rpdos().isEmpty());
        QVERIFY(client.pdos()[0].fields.isEmpty());
        QVERIFY(!send->isEnabled());
    }
    void canopenDiscoversAndSendsHighNumberedRpdo()
    {
        QList<QPair<quint16, QByteArray>> wire;
        CanopenClient client([&](quint16 id, const QByteArray &data)
        {
            wire.append({id, data});
            return QString{};
        });
        QVERIFY(client.start(0x10));
        client.receiveFrame(0x710, QByteArray::fromHex("05"));

        CanopenSdoPanel dictionary(&client, 0x10, nullptr);
        CanopenRpdoPanel panel(&client, &dictionary, nullptr);
        auto *scan = panel.findChild<QPushButton *>("canopenReadRpdo");
        auto *selection = panel.findChild<QComboBox *>("canopenRpdoSelection");
        auto *fields = panel.findChild<QTableWidget *>("canopenRpdoFields");
        auto *preview = panel.findChild<QLabel *>("canopenRpdoPreview");
        auto *send = panel.findChild<QPushButton *>("canopenSendRpdo");
        QVERIFY(scan && selection && fields && preview && send);
        scan->click();
        QVERIFY(client.readingRpdoMappings());
        for (quint16 index = 0x1400; index < 0x15FF; ++index)
        {
            QCOMPARE(wire.size(), 1);
            auto missing = wire.takeFirst().second;
            QCOMPARE(qFromLittleEndian<quint16>(missing.constData() + 1), index);
            QCOMPARE(quint8(missing[3]), quint8(1));
            missing[0] = char(0x80);
            qToLittleEndian<quint32>(0x06020000, missing.data() + 4);
            client.receiveFrame(0x590, missing);
        }
        QCOMPARE(wire.takeFirst().second, QByteArray::fromHex("40FF150100000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("43FF150132040000"));
        QCOMPARE(wire.takeFirst().second, QByteArray::fromHex("40FF170000000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("4FFF170002000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("43FF170120000610"));
        client.receiveFrame(0x590, QByteArray::fromHex("43FF170210001710"));
        client.receiveFrame(0x590, QByteArray::fromHex("4FFF1502FF000000"));
        client.receiveFrame(0x590, QByteArray::fromHex("80FF150511000906"));
        QVERIFY(!client.readingRpdoMappings());
        QCOMPARE(client.rpdos().keys(), QList<int>{511});
        QCOMPARE(selection->currentText(), QStringLiteral("RPDO 512"));
        QCOMPARE(fields->rowCount(), 2);
        QCOMPARE(fields->item(0, 2)->text(), QStringLiteral("UNSIGNED32"));
        QCOMPARE(fields->item(1, 2)->text(), QStringLiteral("UNSIGNED16"));
        fields->item(0, 3)->setText("65536");
        fields->item(1, 3)->setText("65536");
        QVERIFY(!send->isEnabled());
        fields->item(1, 3)->setText("500");
        QCOMPARE(preview->text(), QStringLiteral("0x432 [6] 00 00 01 00 F4 01"));
        QVERIFY(send->isEnabled());
        wire.clear();
        send->click();
        QCOMPARE(wire.size(), 1);
        QCOMPARE(wire.constFirst().first, quint16(0x432));
        QCOMPARE(wire.constFirst().second, QByteArray::fromHex("00000100F401"));
    }
    void canopenRemapsOnePdoAndReadsBackPartialFailure()
    {
        QList<QByteArray> requests;
        QList<QByteArray> writes;
        CanopenClient client([&](quint16 id, const QByteArray &frame)
        {
            if (id != 0x610)
                return QStringLiteral("unexpected COB-ID");
            requests.append(frame);
            return QString{};
        });
        const auto key = [](int index, int subindex) { return (index << 8) | subindex; };
        QMap<int, QByteArray> device{
            {key(0x1800, 1), QByteArray::fromHex("90010040")},
            {key(0x1800, 2), QByteArray::fromHex("FF")},
            {key(0x1800, 5), QByteArray::fromHex("6400")},
            {key(0x1A00, 0), QByteArray::fromHex("01")},
            {key(0x1A00, 1), QByteArray::fromHex("10010120")}
        };
        bool rejectSecondEntry = false;
        const auto respond = [&]
        {
            for (int i = 0; i < 200 && !requests.isEmpty(); ++i)
            {
                const auto frame = requests.takeFirst();
                const int index = qFromLittleEndian<quint16>(frame.constData() + 1);
                const int subindex = quint8(frame[3]);
                const auto object = key(index, subindex);
                QByteArray reply(8, '\0');
                reply.replace(1, 3, frame.mid(1, 3));
                if (frame[0] == 0x40)
                {
                    QVERIFY(device.contains(object));
                    const auto value = device.value(object);
                    reply[0] = char(0x43 | ((4 - value.size()) << 2));
                    reply.replace(4, value.size(), value);
                }
                else
                {
                    const int bytes = 4 - ((quint8(frame[0]) >> 2) & 3);
                    writes.append(frame);
                    if (index == 0x1A00)
                    {
                        QVERIFY(qFromLittleEndian<quint32>(device.value(key(0x1800, 1)).constData()) & 0x80000000U);
                        if (subindex)
                            QCOMPARE(device.value(key(0x1A00, 0)), QByteArray(1, '\0'));
                    }
                    if (object == key(0x1A00, 2) && rejectSecondEntry)
                    {
                        reply[0] = char(0x80);
                        qToLittleEndian<quint32>(0x06040041, reply.data() + 4);
                    }
                    else
                    {
                        device[object] = frame.mid(4, bytes);
                        reply[0] = 0x60;
                    }
                }
                client.receiveFrame(0x590, reply);
            }
            QVERIFY(requests.isEmpty());
        };

        QVERIFY(client.start(0x10));
        client.receiveFrame(0x710, QByteArray::fromHex("7F"));
        QVERIFY(client.readPdoConfiguration(false, 0));
        respond();
        QVERIFY(client.canApplyPdoConfiguration());
        const auto original = *client.originalPdoConfiguration();
        auto desired = original;
        desired.cobId = 0x40000191;
        desired.mapping = {0x20010108, 0x20010208};
        desired.transmissionType = 1;
        desired.eventTimerMs = 25;
        QVERIFY(client.applyPdoConfiguration(desired).isEmpty());
        QVERIFY(!client.canSelectNode());
        respond();
        const QList<QByteArray> expectedWrites{
            QByteArray::fromHex("23001801900100C0"), // disable old PDO
            QByteArray::fromHex("23001801910100C0"), // set the new COB-ID while disabled
            QByteArray::fromHex("2F00180201000000"),
            QByteArray::fromHex("2B00180519000000"),
            QByteArray::fromHex("2F001A0000000000"),
            QByteArray::fromHex("23001A0108010120"),
            QByteArray::fromHex("23001A0208020120"),
            QByteArray::fromHex("2F001A0002000000"),
            QByteArray::fromHex("2300180191010040")
        };
        QCOMPARE(writes, expectedWrites);
        QVERIFY(client.pdoObservationComplete());
        QVERIFY(*client.originalPdoConfiguration() == original);
        QVERIFY(*client.observedPdoConfiguration() == desired);
        QVERIFY(client.pdoConfigurationStatus().contains(QStringLiteral("已读回核对")));
        QVERIFY(!client.canApplyPdoConfiguration());

        writes.clear();
        CanopenPdoEditorPanel panel(&client, nullptr);
        auto *load = panel.findChild<QPushButton *>("canopenLoadPdoConfiguration");
        auto *apply = panel.findChild<QPushButton *>("canopenApplyPdoConfiguration");
        auto *mapping = panel.findChild<QPlainTextEdit *>("canopenPdoDraftMapping");
        auto *status = panel.findChild<QLabel *>("canopenPdoConfigurationStatus");
        QVERIFY(load && apply && mapping && status);
        load->click();
        respond();
        QVERIFY(mapping->toPlainText().contains(QStringLiteral("0x2001:02 8")));
        mapping->setPlainText("0x2001:03 0");
        QVERIFY(!apply->isEnabled());
        mapping->setPlainText("0x2001:03 8\n0x2001:04 8");
        desired.mapping = {0x20010308, 0x20010408};
        rejectSecondEntry = true;
        QVERIFY(apply->isEnabled());
        apply->click();
        respond();
        QVERIFY(client.pdoObservationComplete());
        QCOMPARE(*client.observedPdoConfiguration()->cobId, quint32(0xC0000191));
        QVERIFY(client.observedPdoConfiguration()->mapping.isEmpty());
        QVERIFY(client.pdoConfigurationStatus().contains(QStringLiteral("写入映射条目 2失败")));
        QVERIFY(status->text().contains(QStringLiteral("已读回设备当前配置")));
        QVERIFY(!writes.contains(expectedWrites.last()));

        QVERIFY(client.readPdoConfiguration(false, 0));
        respond();
        writes.clear();
        device[key(0x1800, 2)] = QByteArray::fromHex("02");
        QVERIFY(client.applyPdoConfiguration(desired).isEmpty());
        respond();
        QVERIFY(writes.isEmpty());
        QVERIFY(client.pdoConfigurationStatus().contains(QStringLiteral("设备配置已变化")));
    }
    void canopenPeriodicSyncWrapsAndStops()
    {
        QList<QByteArray> sent;
        QString sendError;
        CanopenClient client([&](quint16 id, const QByteArray &data)
        {
            if (id != 0x080)
                return QStringLiteral("unexpected COB-ID");
            sent.append(data);
            return sendError;
        });
        QSignalSpy status(&client, &CanopenClient::syncStatusChanged);
        QVERIFY(!client.startPeriodicSync(10, 0).isEmpty());
        QVERIFY(client.start(0x10));
        QVERIFY(!client.startPeriodicSync(0, 0).isEmpty());
        QVERIFY(!client.startPeriodicSync(10, 1).isEmpty());
        QVERIFY(client.startPeriodicSync(10, 3).isEmpty());
        QVERIFY(!client.sendSync().isEmpty());
        QTRY_VERIFY_WITH_TIMEOUT(sent.size() >= 5, 600);
        QCOMPARE(sent.mid(0, 5), QList<QByteArray>({
            QByteArray(1, char(1)), QByteArray(1, char(2)), QByteArray(1, char(3)),
            QByteArray(1, char(1)), QByteArray(1, char(2))}));
        client.stopPeriodicSync();
        QVERIFY(!client.periodicSyncRunning());
        const auto stopped = sent.size();
        QTest::qWait(35);
        QCOMPARE(sent.size(), stopped);

        QVERIFY(client.startPeriodicSync(10, 0).isEmpty());
        QTRY_VERIFY_WITH_TIMEOUT(sent.size() > stopped, 400);
        QVERIFY(sent.constLast().isEmpty());
        sendError = QStringLiteral("test error");
        QTRY_VERIFY_WITH_TIMEOUT(!client.periodicSyncRunning(), 400);
        QVERIFY(status.constLast().first().toString().contains(sendError));
        sendError.clear();
        QVERIFY(client.startPeriodicSync(10, 0).isEmpty());
        client.receiveFrame(0x080, {});
        QVERIFY(!client.periodicSyncRunning());
        QVERIFY(!client.startPeriodicSync(10, 0).isEmpty());
        client.stop();
        QVERIFY(client.start(0x10));
        QVERIFY(client.startPeriodicSync(10, 0).isEmpty());
        client.stop();
        QVERIFY(!client.periodicSyncRunning());
    }
    void parserRatioValuesBecomePercentages()
    {
        ProtocolParser p;
        ProtocolFrame latest;
        MachineStatus status;
        p.setFrameHandler([&](const auto &f) { latest = f; });
        p.setStatusHandler([&](const auto &s) { status = s; });

        // 与 Rust encode_frame(0.02, 0.03, 140, 150) 相同的固定字节样例。
        const auto packet = QByteArray::fromHex("ff0ad7a33c8fc2f53c00000c4300001643ee");
        p.feed(packet.left(7));
        QCOMPARE(p.frameCount(), quint64(0));
        p.feed(packet.mid(7));
        QCOMPARE(p.frameCount(), quint64(1));
        QCOMPARE(p.errorCount(), quint64(0));
        QVERIFY(qAbs(latest.crushRate - 2.0) < 1e-5);
        QVERIFY(qAbs(latest.impurityRate - 3.0) < 1e-5);
        QCOMPARE(latest.rpm, 140.0);
        QCOMPARE(latest.targetRpm, 150.0);
        QVERIFY(qAbs(status.crushRate - 2.0) < 1e-5);
        QVERIFY(qAbs(status.impurityRate - 3.0) < 1e-5);

        p.feed(frame(0.04f, 0.05f, 140, 150));
        QVERIFY(qAbs(status.crushRateAvg - 3.0) < 1e-5);
        QVERIFY(qAbs(status.impurityRateAvg - 4.0) < 1e-5);

        p.resetSession();
        p.feed(frame(0.021f, 0.03f, 140, 150));
        QVERIFY(qAbs(latest.crushRate - 2.1) < 1e-5);
        QVERIFY(qAbs(latest.impurityRate - 3.0) < 1e-5);

        p.feed(frame(0.0f, 1.0f, 0, 0));
        QCOMPARE(latest.crushRate, 0.0);
        QCOMPARE(latest.impurityRate, 100.0);
    }
    void parserFragmentationAndSessionTime()
    {
        for (int cut = 1; cut < 18; ++cut)
        {
            ProtocolParser p;
            p.feed(frame().left(cut));
            QCOMPARE(p.frameCount(), 0);
            p.feed(frame().mid(cut));
            QCOMPARE(p.frameCount(), 1);
        }
        ProtocolParser p;
        QString text;
        p.setTextHandler([&](const auto &bytes) { text += QString::fromUtf8(bytes); });
        ProtocolFrame latest;
        p.setFrameHandler([&](auto &f) { latest = f; });
        p.feed(QByteArray("ready\n") + frame() + frame());
        QCOMPARE(p.frameCount(), 2);
        QCOMPARE(text, QString("ready\n"));
        QCOMPARE(latest.targetRpm, 1500.0);
        const double before = latest.time;
        QTest::qWait(100);
        p.resetStream();
        p.feed(frame());
        QVERIFY(latest.time - before >= .08);
        p.resetSession();
        p.feed(frame(0.5f));
        QCOMPARE(latest.index, quint64(0));
        QVERIFY(latest.time < .05);
        MachineStatus status;
        p.setStatusHandler([&](auto &s) { status = s; });
        p.feed(frame(0.3f));
        QVERIFY(qAbs(status.crushRateAvg - 40.0) < 1e-5);
    }
    void archivePersistenceAndRecovery()
    {
        const auto path = m_dir.filePath("persistent.swave");
        {
            SampleArchive archive;
            QVERIFY(archive.create(path));
            double values[] = {1, 2, 3, 4};
            QVERIFY(archive.append(0, values));
            QVERIFY(archive.append(2.5, values));
            QVERIFY(archive.flush());
            QVERIFY(!archive.append(1, values));
            QCOMPARE(archive.count(), 2);
        }
        QVERIFY(QFile::exists(path));
        QFile file(path);
        QVERIFY(file.open(QIODevice::Append));
        QCOMPARE(file.write("partial"), 7);
        file.close();
        SampleArchive opened;
        QVERIFY(opened.open(path));
        QCOMPARE(opened.count(), 2);
        QCOMPARE(opened.ignoredTailBytes(), 7);
        double x;
        QVERIFY(opened.lastX(x));
        QCOMPARE(x, 2.5);
        int count = 0;
        double foundTime = 0, foundTarget = 0;
        QVERIFY(opened.forEachSampleInRange(2, 3,
                                            [&](double t, const double *v)
                                            {
                                                foundTime = t;
                                                foundTarget = v[3];
                                                ++count;
                                                return true;
                                            }));
        QCOMPARE(count, 1);
        QCOMPARE(foundTime, 2.5);
        QCOMPARE(foundTarget, 4.0);
        QVERIFY(!opened.open(m_dir.filePath("missing.swave")));
        QCOMPARE(opened.count(), 2);
    }
    void exportSnapshotCancellationAndTarget()
    {
        const auto source = m_dir.filePath("export_source.swave");
        SampleArchive archive;
        QVERIFY(archive.create(source));
        double values[] = {10, 2, 1450, 1500};
        for (int i = 0; i < 200; ++i)
            QVERIFY(archive.append(i * .1, values));
        QVERIFY(archive.flush());
        auto state = std::make_shared<ExportState>();
        state->total = 100;
        auto path = m_dir.filePath("data.json");
        auto result = exportSession(source, path, state);
        QVERIFY2(result.ok, qPrintable(result.error));
        QFile json(path);
        QVERIFY(json.open(QIODevice::ReadOnly));
        const auto doc = QJsonDocument::fromJson(json.readAll());
        QCOMPARE(doc.object()["samples"].toArray().size(), 100);
        QCOMPARE(doc.object()["samples"].toArray()[0].toObject()["target_speed"].toDouble(),
                 1500.0);
        path = m_dir.filePath("data.csv");
        result = exportSession(source, path, state);
        QVERIFY(result.ok);
        QFile csv(path);
        QVERIFY(csv.open(QIODevice::ReadOnly));
        const auto original = csv.readAll();
        QVERIFY(original.contains("target_speed"));
        csv.close();
        state->cancelled.store(true);
        result = exportSession(source, path, state);
        QVERIFY(result.cancelled);
        QVERIFY(csv.open(QIODevice::ReadOnly));
        QCOMPARE(csv.readAll(), original);
        state->cancelled.store(false);
        result = exportSession(source, source, state);
        QVERIFY(!result.ok);
    }
    void saveAsIncludesPendingAndKeepsOriginal()
    {
        const auto original = m_dir.filePath("original.swave"), copy = m_dir.filePath("copy.swave");
        SampleArchive archive;
        QVERIFY(archive.create(original));
        double values[] = {1, 2, 3, 4};
        QVERIFY(archive.append(0, values));
        QVERIFY(archive.flush());
        QVERIFY(archive.append(1, values));
        QVERIFY(archive.saveAs(copy));
        QCOMPARE(archive.count(), 2);
        QCOMPARE(archive.bufferFileName(), copy);
        QVERIFY(archive.append(2, values));
        QVERIFY(archive.flush());
        SampleArchive old;
        QVERIFY(old.open(original));
        QCOMPARE(old.count(), 1);
        SampleArchive saved;
        QVERIFY(saved.open(copy));
        QCOMPARE(saved.count(), 3);
    }
    void failedWriteCanBeSavedElsewhere()
    {
#ifdef Q_OS_LINUX
        const auto original = m_dir.filePath("limited.swave"),
                   recovered = m_dir.filePath("recovered.swave");
        SampleArchive archive;
        QVERIFY(archive.create(original));
        double values[] = {1, 2, 3, 4};
        QVERIFY(archive.append(0, values));
        QVERIFY(archive.append(1, values));
        struct rlimit previous;
        QCOMPARE(getrlimit(RLIMIT_FSIZE, &previous), 0);
        const auto handler = signal(SIGXFSZ, SIG_IGN);
        auto restore = qScopeGuard(
            [&]
            {
                setrlimit(RLIMIT_FSIZE, &previous);
                signal(SIGXFSZ, handler);
            });
        auto limited = previous;
        limited.rlim_cur = 64;
        QCOMPARE(setrlimit(RLIMIT_FSIZE, &limited), 0);
        QVERIFY(!archive.flush());
        QCOMPARE(archive.count(), 2);
        QVERIFY(!archive.errorString().isEmpty());
        QCOMPARE(setrlimit(RLIMIT_FSIZE, &previous), 0);
        QVERIFY2(archive.saveAs(recovered), qPrintable(archive.errorString()));
        SampleArchive saved;
        QVERIFY(saved.open(recovered));
        QCOMPARE(saved.count(), 2);
        double last;
        QVERIFY(saved.lastX(last));
        QCOMPARE(last, 1.0);
#else
        QSKIP("此写入失败模拟使用 Linux 文件大小限制。");
#endif
    }
    void boundedViewRetainsPeaksAndStats()
    {
        const auto path = m_dir.filePath("long.swave");
        SampleArchive archive;
        QVERIFY(archive.create(path));
        for (int i = 0; i < 30000; ++i)
        {
            double values[] = {i == 12345 ? 100. : 1., 2., 1450., 1500.};
            QVERIFY(archive.append(i * .01, values));
        }
        QVERIFY(archive.flush());
        auto cancel = std::make_shared<std::atomic_bool>(false);
        const auto view = readSessionView(path, 0, 300, cancel);
        QVERIFY(view.error.isEmpty());
        QCOMPARE(view.count, 30000);
        QVERIFY(view.points.size() <= 4000);
        QCOMPARE(view.stats[0].max, 100.0);
        bool peak = false;
        for (const auto &p : view.points)
            if (p.values[0] == 100)
                peak = true;
        QVERIFY(peak);
        WavePanel panel;
        QVERIFY(panel.openSession(path));
        auto *quality = panel.findChild<QCustomPlot *>("qualityPlot");
        quality->xAxis->setRange(0, 30000);
        QTRY_VERIFY_WITH_TIMEOUT(quality->graph(0)->dataCount() > 0 &&
                                     (quality->graph(0)->data()->constEnd() - 1)->key > 299.9,
                                 3000);
        // 抽稀后的点距可以很大，但连续的原始数据不能被画成断线。
        for (const auto &point : *quality->graph(0)->data())
            QVERIFY(qIsFinite(point.value));
    }
    void disconnectedAndStaleStatus()
    {
        StatusPanel panel;
        StatusPanel bound;
        panel.setConnected(true);
        bound.setConnected(true);
        MachineStatus status;
        status.running = true;
        status.rpm = 1450;
        status.rpmTarget = 1500;
        panel.updateStatus(status);
        QVERIFY(hasText(&panel, QString::fromUtf8("运行中")));
        QVERIFY(hasText(&panel, QString("1450 rpm")));
        QVERIFY(hasText(&panel, QString("1500 rpm")));
        QVERIFY(hasText(&panel, QString("-50 rpm")));
        TelemetrySample speed;
        speed.rpm = 1450;
        bound.updateTelemetry(speed);
        TelemetrySample setpoint;
        setpoint.targetRpm = 1500;
        bound.updateTelemetry(setpoint);
        bound.refreshFreshness();
        QVERIFY(hasText(&bound, QStringLiteral("-50 rpm")));
        QTest::qWait(2100);
        setpoint.crushRate = 12.3;
        bound.updateTelemetry(setpoint);
        QVERIFY(hasText(&bound, QStringLiteral("12.3 %")));
        QVERIFY(hasText(&bound, QStringLiteral("1500 rpm")));
        QVERIFY(!hasText(&bound, QStringLiteral("1450 rpm")));
        QVERIFY(!hasText(&bound, QStringLiteral("-50 rpm")));
        panel.refreshFreshness();
        QVERIFY(hasText(&panel, QString::fromUtf8("数据过期")));
        QVERIFY(!hasText(&panel, QString("1450 rpm")));
        QVERIFY(!hasText(&panel, QString("1500 rpm")));
        QVERIFY(!hasText(&panel, QString("-50 rpm")));
        panel.updateStatus(status);
        QVERIFY(hasText(&panel, QString("1450 rpm")));
        panel.setConnected(false);
        QVERIFY(hasText(&panel, QString::fromUtf8("未连接")));
        QVERIFY(!hasText(&panel, QString::fromUtf8("运行中")));
        QVERIFY(!hasText(&panel, QString("1450 rpm")));
        panel.setConnected(true);
        QVERIFY(hasText(&panel, QString::fromUtf8("等待数据")));
    }
    void consoleReopensAndOldLayoutMigrates()
    {
        QSettings settings;
        // 模拟上一版：控制台在底部且已关闭的布局。
        QMainWindow legacy;
        auto *oldDock = new QDockWidget(&legacy);
        oldDock->setObjectName("consoleDock");
        legacy.addDockWidget(Qt::BottomDockWidgetArea, oldDock);
        oldDock->hide();
        settings.setValue("window/layoutVersion", 0);
        settings.setValue("window/state", legacy.saveState());
        MainWindow w;
        w.show();
        w.resize(1600, 1000);
        auto *dock = w.findChild<QDockWidget *>("consoleDock");
        auto *action = w.findChild<QAction *>("showConsoleAction");
        auto *toolbar = w.findChild<QToolBar *>("viewToolbar");
        QVERIFY(dock && action && toolbar);
        QCOMPARE(w.dockWidgetArea(dock), Qt::RightDockWidgetArea);
        QTRY_VERIFY(dock->isVisible());
        QTRY_VERIFY(dock->width() >= 460);
        QVERIFY(dock->close());
        QVERIFY(!dock->isVisible());
        QVERIFY(!action->isChecked());
        QVERIFY(action->isEnabled());
        auto *button = qobject_cast<QToolButton *>(toolbar->widgetForAction(action));
        QVERIFY(button && button->isVisible());
        QVERIFY(!button->isChecked());
        QTest::mouseClick(button, Qt::LeftButton);
        QTRY_VERIFY(dock->isVisible());
        QVERIFY(action->isChecked());
        dock->close();
        w.activateWindow();
        w.setFocus();
        QTRY_VERIFY(w.isActiveWindow());
        QTest::keyClick(&w, Qt::Key_L, Qt::ControlModifier);
        QTRY_VERIFY(dock->isVisible());
        w.addDockWidget(Qt::BottomDockWidgetArea, dock);
        dock->close();
        w.resetLayout();
        QCOMPARE(w.dockWidgetArea(dock), Qt::RightDockWidgetArea);
        QTRY_VERIFY(dock->isVisible());
        QTRY_VERIFY(w.findChild<QCustomPlot *>("qualityPlot")->height() >= 150);
        QTRY_VERIFY(w.findChild<QCustomPlot *>("speedPlot")->height() >= 150);
        w.close();
        // 当前版仍记住用户主动关闭的状态，且关闭后始终保留入口。
        MainWindow restored;
        restored.show();
        auto *restoredDock = restored.findChild<QDockWidget *>("consoleDock");
        restoredDock->close();
        restored.close();
        MainWindow hidden;
        hidden.show();
        QVERIFY(!hidden.findChild<QDockWidget *>("consoleDock")->isVisible());
        hidden.findChild<QAction *>("showConsoleAction")->trigger();
        QTRY_VERIFY(hidden.findChild<QDockWidget *>("consoleDock")->isVisible());
        hidden.close();
    }
    void timeAxisNeverShowsNegativeTime()
    {
        WavePanel panel;
        panel.resize(1000, 650);
        panel.show();
        auto *quality = panel.findChild<QCustomPlot *>("qualityPlot");
        auto *speed = panel.findChild<QCustomPlot *>("speedPlot");
        quality->xAxis->setRange(-5, 5);
        QCOMPARE(quality->xAxis->range().lower, 0.0);
        QCOMPARE(quality->xAxis->range().upper, 10.0);
        QCOMPARE(speed->xAxis->range().lower, 0.0);
        speed->xAxis->setRange(-30, -20);
        QCOMPARE(speed->xAxis->range().lower, 0.0);
        QCOMPARE(speed->xAxis->range().upper, 10.0);
        QCOMPARE(quality->xAxis->range().upper, 10.0);
        QTest::qWait(50);
        const QPoint center = quality->axisRect()->rect().center();
        QWheelEvent wheel(QPointF(center), QPointF(quality->mapToGlobal(center)), QPoint(),
                          QPoint(0, -120), Qt::NoButton, Qt::NoModifier, Qt::NoScrollPhase, false);
        QCoreApplication::sendEvent(quality, &wheel);
        QVERIFY(quality->xAxis->range().lower >= 0);
        QVERIFY(quality->xAxis->range().size() > 10);
        QCOMPARE(quality->xAxis->range().lower, speed->xAxis->range().lower);
        QCOMPARE(quality->xAxis->range().upper, speed->xAxis->range().upper);
    }
    void recordingFreezeReplayAndExit()
    {
        MainWindow w;
        w.show();
        auto *wave = w.findChild<WavePanel *>();
        auto *rec = w.findChild<RecordingPanel *>();
        wave->startRecording();
        QVERIFY(wave->isRecording());
        for (int i = 0; i < 20; ++i)
        {
            appendSample(wave);
            QTest::qWait(2);
        }
        const auto path = wave->bufferFileName();
        QCOMPARE(wave->sampleCount(), 20);
        QVERIFY(wave->flushRecording());
        QVERIFY(QMetaObject::invokeMethod(wave, "togglePause", Q_ARG(bool, true)));
        appendSample(wave);
        QCOMPARE(wave->sampleCount(), 21);
        QVERIFY(QMetaObject::invokeMethod(wave, "togglePause", Q_ARG(bool, false)));
        auto *quality = wave->findChild<QCustomPlot *>("qualityPlot");
        const auto plottedBeforeStop = quality->graph(0)->dataCount();
        QCOMPARE(plottedBeforeStop, 21);
        auto *recordButton = rec->findChild<QPushButton *>("primaryButton");
        QVERIFY(recordButton);
        recordButton->click();
        QVERIFY(!wave->isRecording());
        appendSample(wave);
        QCOMPARE(wave->sampleCount(), 21);
        QCOMPARE(quality->graph(0)->dataCount(), plottedBeforeStop);
        wave->clearData();
        QCOMPARE(wave->sampleCount(), 0);
        appendSample(wave, 40.0);
        QCOMPARE(wave->sampleCount(), 1);
        QVERIFY(wave->lastTime() < .05);
        QMetaObject::invokeMethod(rec, "refreshStats");
        for (auto *l : rec->findChildren<QLabel *>())
            if (l->text().contains(QString::fromUtf8("点/秒")))
                QVERIFY(!l->text().startsWith('-'));
        QVERIFY(wave->stopRecording());
        QVERIFY(!wave->isRecording());
        QVERIFY(wave->openSession(path));
        QVERIFY(wave->isPlayback());
        QCOMPARE(wave->sampleCount(), 21);
        QTRY_VERIFY_WITH_TIMEOUT(
            wave->findChildren<QCustomPlot *>().first()->graph(0)->dataCount() > 0, 3000);
        const auto exported = m_dir.filePath("gui.csv");
        QSignalSpy spy(wave, &WavePanel::exportFinished);
        QVERIFY(wave->exportDataTo(exported));
        QTRY_COMPARE(spy.count(), 1);
        QVERIFY(spy.at(0).at(0).toBool());
        const auto plots = wave->findChildren<QCustomPlot *>();
        QCOMPARE(plots.size(), 3);
        QCOMPARE(plots[1]->graphCount(), 2);
        w.close();
        QVERIFY(QFile::exists(path));
        SampleArchive persisted;
        QVERIFY(persisted.open(path));
        QCOMPARE(persisted.count(), 21);
    }
    void closeFlushesPendingAndCommandFailureKeepsText()
    {
        QString path;
        {
            MainWindow w;
            auto *wave = w.findChild<WavePanel *>();
            wave->startRecording();
            path = wave->bufferFileName();
            wave->addData(.2, {1, 2, 3, 4});
            QCOMPARE(wave->sampleCount(), 1);
            w.close();
        }
        SampleArchive archive;
        QVERIFY(archive.open(path));
        QCOMPARE(archive.count(), 1);
        CommandBar command;
        command.setConnected(true);
        auto *input = command.findChild<QLineEdit *>();
        input->setText("test");
        QMetaObject::invokeMethod(&command, "submit");
        QCOMPARE(input->text(), QString("test"));
        command.acceptSubmission();
        QVERIFY(input->text().isEmpty());
        QTest::keyClick(input, Qt::Key_Up);
        QCOMPARE(input->text(), QString("test"));
    }
    void pseudoTerminalRoundTrip()
    {
#ifdef Q_OS_LINUX
        const int consoleMaster = posix_openpt(O_RDWR | O_NOCTTY | O_NONBLOCK);
        QVERIFY(consoleMaster >= 0);
        auto cleanupConsole = qScopeGuard([&] { ::close(consoleMaster); });
        QCOMPARE(grantpt(consoleMaster), 0);
        QCOMPARE(unlockpt(consoleMaster), 0);
        const auto consoleName = QString::fromLocal8Bit(ptsname(consoleMaster));
        MainWindow w;
        auto *wave = w.findChild<WavePanel *>();
        wave->startRecording();
        QVERIFY(wave->isRecording());
        auto *console = w.findChild<SerialPanel *>("consoleUartPanel");
        auto *consolePorts = console->findChild<QComboBox *>("serialPortCombo");
        consolePorts->addItem(consoleName, consoleName);
        consolePorts->setCurrentIndex(consolePorts->count() - 1);
        QVERIFY(QMetaObject::invokeMethod(console, "onOpenClicked"));
        QVERIFY(console->isOpen());
        const QByteArray statusText("device ready\n");
        QCOMPARE(::write(consoleMaster, statusText.constData(), statusText.size()), statusText.size());
        appendSample(wave);
        appendSample(wave);
        appendSample(wave);
        QCOMPARE(wave->sampleCount(), 3);
        QTRY_VERIFY(
            w.findChild<LogPanel *>()->findChild<QPlainTextEdit *>()->toPlainText().contains(
                "device ready"));
        auto *command = w.findChild<CommandBar *>();
        auto *input = command->findChild<QLineEdit *>();
        input->setText("ping");
        QVERIFY(QMetaObject::invokeMethod(command, "submit"));
        QVERIFY(input->text().isEmpty());
        QByteArray received;
        auto gotReply = [&]
        {
            char bytes[128];
            const auto size = ::read(consoleMaster, bytes, sizeof(bytes));
            if (size > 0)
                received.append(bytes, size);
            return received.contains("ping\r\n");
        };
        QTRY_VERIFY_WITH_TIMEOUT(gotReply(), 2000);
        QTRY_COMPARE(console->transmittedBytes(), quint64(6));
        command->findChild<QComboBox *>("sendFormatCombo")->setCurrentIndex(1);
        input->setText("AA 55 00 FF");
        QVERIFY(QMetaObject::invokeMethod(command, "submit"));
        auto gotHex = [&]
        {
            char bytes[128];
            const auto count = ::read(consoleMaster, bytes, sizeof(bytes));
            if (count > 0)
                received.append(bytes, count);
            return received.endsWith(QByteArray::fromHex("aa5500ff"));
        };
        QTRY_VERIFY_WITH_TIMEOUT(gotHex(), 2000);
        QCOMPARE(received, QByteArray("ping\r\n") + QByteArray::fromHex("aa5500ff"));
        QTRY_COMPARE(console->transmittedBytes(), quint64(10));
        QVector<QString> commandEvents;
        for (const auto &event : wave->sessionEvents())
            if (event.type == "command")
                commandEvents.append(event.message);
        QCOMPARE(commandEvents.size(), 2);
        QVERIFY(commandEvents[0].contains("ping\r\n"));
        QVERIFY(commandEvents[1].contains("[HEX] AA 55 00 FF"));

        auto *terminal = w.findChild<UartTerminal *>();
        auto *terminalView = terminal->findChild<QPlainTextEdit *>("uartTerminalView");
        auto *tabs = w.findChild<QTabBar *>("consoleTabs");
        auto *commandPage = w.findChild<QWidget *>("consoleCommandPage");
        auto *logPanel = w.findChild<LogPanel *>();
        w.show();
        w.findChild<QDockWidget *>("consoleDock")->show();
        QCOMPARE(tabs->count(), 4);
        QCOMPARE(tabs->tabText(1), QString("UART 终端"));
        QCOMPARE(tabs->tabText(2), QString("CANopen"));
        tabs->setCurrentIndex(0);
        QVERIFY(command->isVisible());
        tabs->setCurrentIndex(1);
        QVERIFY(commandPage->isHidden());
        QTRY_VERIFY(terminalView->hasFocus());
        logPanel->findChild<QComboBox *>("receiveLogMode")->setCurrentIndex(2);
        const QByteArray shellOutput("\x1b[32mshell\x1b[0m> ");
        QCOMPARE(::write(consoleMaster, shellOutput.constData(), shellOutput.size()), shellOutput.size());
        QTRY_VERIFY(terminalView->toPlainText().endsWith("shell> "));
        QVERIFY(!logPanel->findChild<QPlainTextEdit *>("logView")->toPlainText().contains("shell> "));

        QTest::keyClicks(terminalView, "help");
        QTest::keyClick(terminalView, Qt::Key_Return);
        QTest::keyClick(terminalView, Qt::Key_Up);
        QTest::keyClick(terminalView, Qt::Key_Tab);
        QTest::keyClick(terminalView, Qt::Key_Backspace);
        QTest::keyClick(terminalView, Qt::Key_C, Qt::ControlModifier);
        QTest::keyClick(terminalView, Qt::Key_F, Qt::ControlModifier);
        terminal->findChild<QComboBox *>("terminalEnter")->setCurrentText("CRLF");
        terminal->findChild<QComboBox *>("terminalBackspace")->setCurrentText("BS");
        QTest::keyClick(terminalView, Qt::Key_Return);
        QTest::keyClick(terminalView, Qt::Key_Backspace);
        QApplication::clipboard()->setText("one\r\ntwo\n");
        QTest::keyClick(terminalView, Qt::Key_V, Qt::ControlModifier | Qt::ShiftModifier);
        const QByteArray expectedKeys("help\r\x1b[A\t\x7f\x03\x06\r\n\bone\r\ntwo\r\n");
        auto gotKeys = [&]
        {
            char bytes[128];
            const auto count = ::read(consoleMaster, bytes, sizeof(bytes));
            if (count > 0)
                received.append(bytes, count);
            return received.endsWith(expectedKeys);
        };
        QTRY_VERIFY_WITH_TIMEOUT(gotKeys(), 2000);
        QCOMPARE(tabs->currentIndex(), 1);
        QCOMPARE(wave->sampleCount(), 3);
        w.findChild<QAction *>("searchLogAction")->trigger();
        QCOMPARE(tabs->currentIndex(), 0);
        QVERIFY(commandPage->isVisible());
        QVERIFY(logPanel->findChild<QLineEdit *>("logSearch")->hasFocus());
        tabs->setCurrentIndex(2);
        QVERIFY(w.findChild<QWidget *>("canopenConsolePage")->isVisible());
        QVERIFY(!logPanel->isVisible());
        tabs->setCurrentIndex(0);
        QTRY_VERIFY(logPanel->y() < commandPage->height() / 2);
        const auto compactScreenshot = qEnvironmentVariable("SERIAL_WAVE_COMPACT_CONSOLE_SCREENSHOT");
        if (!compactScreenshot.isEmpty())
            QVERIFY(commandPage->grab().save(compactScreenshot));

        auto *getCommands = w.findChild<QPushButton *>("getShellCommands");
        getCommands->click();
        auto *shellDialog = w.findChild<QDialog *>("shellCommandDialog");
        QVERIFY(shellDialog->isVisible());
        const QByteArray query("shell-info\r");
        QTRY_VERIFY_WITH_TIMEOUT(([&]
        {
            char bytes[64];
            const auto count = ::read(consoleMaster, bytes, sizeof(bytes));
            if (count > 0)
                received.append(bytes, count);
            return received.endsWith(query);
        }()), 2000);
        auto *table = shellDialog->findChild<QTableWidget *>("shellCommandTable");
        logPanel->findChild<QComboBox *>("receiveLogMode")->setCurrentIndex(2);
        QSignalSpy replyChunks(console, &SerialPanel::dataReceived);
        const QByteArray firstReply("> shell-info\r\nshell-info begin\r\n"
                                    "can_request_id=0x401 can_reply_id=0x402\r\n"
                                    "command name=ping opcode=0x01 help=检查设备是否在线\r\n"
                                    "command name=speed help=");
        const auto help = QString("设置目标转速").toUtf8();
        const auto fragment = firstReply + help.left(1);
        QCOMPARE(::write(consoleMaster, fragment.constData(), fragment.size()), fragment.size());
        QTRY_VERIFY(!replyChunks.isEmpty());
        QCOMPARE(table->rowCount(), 0);
        const auto remainder = help.mid(1) + "\r\nshell-info end\r\n> ";
        QCOMPARE(::write(consoleMaster, remainder.constData(), remainder.size()), remainder.size());
        QTRY_COMPARE(table->rowCount(), 2);
        QCOMPARE(table->item(0, 0)->text(), QString("ping"));
        QCOMPARE(table->item(0, 1)->text(), QString("检查设备是否在线"));
        QCOMPARE(table->item(1, 0)->text(), QString("speed"));
        QCOMPARE(table->item(1, 1)->text(), QString("设置目标转速"));
        const auto tableScreenshot = qEnvironmentVariable("SERIAL_WAVE_COMMAND_TABLE_SCREENSHOT");
        if (!tableScreenshot.isEmpty())
            QVERIFY(shellDialog->grab().save(tableScreenshot));
        shellDialog->close();

        QCOMPARE(tabs->tabText(3), QString("快速设置"));
        tabs->setCurrentIndex(3);
        auto *quick = w.findChild<QWidget *>("quickSettingsPage");
        QVERIFY(quick->isVisible());
        QVERIFY(!logPanel->isVisible());
        auto *autoMode = quick->findChild<QPushButton *>("quickAutoMode");
        QVERIFY(autoMode->isCheckable());
        const auto gotAutoModeRequest = [&](const QByteArray &request)
        {
            char bytes[128];
            const auto count = ::read(consoleMaster, bytes, sizeof(bytes));
            if (count > 0)
                received.append(bytes, count);
            return received.endsWith(request);
        };
        QTRY_VERIFY(gotAutoModeRequest("automode\r"));
        QVERIFY(!autoMode->isEnabled());
        console->dataReceived("\r\nautomode=");
        console->dataReceived("off\r\n");
        QVERIFY(autoMode->isEnabled());
        QVERIFY(!autoMode->isChecked());
        int pendingCount = 0;
        for (auto *button : quick->findChildren<QPushButton *>())
        {
            if (!button->property("pendingParameter").toBool())
                continue;
            QVERIFY(!button->isEnabled());
            ++pendingCount;
        }
        QCOMPARE(pendingCount, 13);
        const auto screenshot = qEnvironmentVariable("SERIAL_WAVE_QUICK_SETTINGS_SCREENSHOT");
        if (!screenshot.isEmpty())
            QVERIFY(quick->grab().save(screenshot));
        auto *logToggle = quick->findChild<QPushButton *>("quickLogToggle");
        logToggle->click();
        QVERIFY(logPanel->isVisible());
        const auto logScreenshot = qEnvironmentVariable("SERIAL_WAVE_LOG_SCREENSHOT");
        if (!logScreenshot.isEmpty())
            QVERIFY(commandPage->grab().save(logScreenshot));
        logToggle->click();
        QVERIFY(!logPanel->isVisible());
        tabs->setCurrentIndex(2);
        QVERIFY(!logPanel->isVisible());
        tabs->setCurrentIndex(3);
        QVERIFY(!logPanel->isVisible());
        w.findChild<QAction *>("searchLogAction")->trigger();
        QVERIFY(logPanel->isVisible());
        logToggle->click();
        auto *target = quick->findChild<QDoubleSpinBox *>("quickTargetRpm");
        auto *setSpeed = quick->findChild<QPushButton *>("quickSetSpeed");
        auto *readSpeed = quick->findChild<QPushButton *>("quickReadSpeed");
        auto *pwm = quick->findChild<QSpinBox *>("quickManualPwm");
        auto *setPwm = quick->findChild<QPushButton *>("quickSetPwm");
        auto *pid = quick->findChild<QComboBox *>("quickPidMode");
        auto *setPid = quick->findChild<QPushButton *>("quickSetPid");
        auto *readPid = quick->findChild<QPushButton *>("quickReadPid");
        QCOMPARE(target->minimum(), -250.0);
        QCOMPARE(target->maximum(), 250.0);
        target->setValue(-123.25);
        QVERIFY(setSpeed->isEnabled());
        QVERIFY(readSpeed->isEnabled());
        auto *speedReply = quick->findChild<QLabel *>("quickSpeedReply");
        auto *actuatorReply = quick->findChild<QLabel *>("quickActuatorReply");
        setSpeed->click();
        QVERIFY(speedReply->text().contains("已排队"));
        QVERIFY(!readSpeed->isEnabled());
        QTRY_VERIFY(gotAutoModeRequest("speed -123.25\r"));
        console->dataReceived("target_rpm=-");
        QVERIFY(!readSpeed->isEnabled());
        console->dataReceived("123.25 raw_rpm=0.00 rpm=0.00 pwm=0\r\n");
        QVERIFY(speedReply->text().contains("设备已接受"));
        readSpeed->click();
        QTRY_VERIFY(gotAutoModeRequest("speed\r"));
        console->dataReceived("target_rpm=-123.25 raw_rpm=0.00 rpm=0.00 pwm=0\r\n");
        QCOMPARE(pwm->minimum(), -1000);
        QCOMPARE(pwm->maximum(), 1000);
        pwm->setValue(-321);
        setPwm->click();
        QTRY_VERIFY(gotAutoModeRequest("pwm -321\r"));
        console->dataReceived("manual_pwm=-321 pid=off\r\n");
        pid->setCurrentIndex(1);
        setPid->click();
        QTRY_VERIFY(gotAutoModeRequest("pid on\r"));
        console->dataReceived("pid=on\r\n");
        pid->setCurrentIndex(0);
        setPid->click();
        QTRY_VERIFY(gotAutoModeRequest("pid off\r"));
        console->dataReceived("pid=off\r\n");
        readPid->click();
        QTRY_VERIFY(gotAutoModeRequest("pid\r"));
        console->dataReceived("pid=off\r\n");
        auto *actuator = quick->findChild<QDoubleSpinBox *>("quickActuatorPosition");
        auto *setActuator = quick->findChild<QPushButton *>("quickSetActuatorPosition");
        QCOMPARE(actuator->minimum(), 0.0);
        QCOMPARE(actuator->maximum(), 30.0);
        QVERIFY(setActuator->isEnabled());
        actuator->setValue(12.5);
        setActuator->click();
        QTRY_VERIFY(gotAutoModeRequest("actuator goto 12.50\r"));
        console->dataReceived("actuator busy\r\n");
        QVERIFY(actuatorReply->text().contains("设备拒绝"));
        setActuator->click();
        QTRY_VERIFY(gotAutoModeRequest("actuator goto 12.50\r"));
        console->dataReceived("actuator command accepted\r\n");
        QVERIFY(actuatorReply->text().contains("设备已接受"));
        autoMode->click();
        QVERIFY(!autoMode->isChecked());
        QVERIFY(!autoMode->isEnabled());
        QTRY_VERIFY(gotAutoModeRequest("automode on\r"));
        console->dataReceived("automode=on\r\n");
        QVERIFY(autoMode->isChecked());
        QVERIFY(autoMode->isEnabled());
        autoMode->click();
        QVERIFY(autoMode->isChecked());
        QTRY_VERIFY(gotAutoModeRequest("automode off\r"));
        console->dataReceived("automode=off\r\n");
        QVERIFY(!autoMode->isChecked());
        QVERIFY(wave->sessionEvents().constLast().message.contains("[UART] automode off"));
        readSpeed->click();
        QTRY_VERIFY_WITH_TIMEOUT(speedReply->text().contains("回执超时"), 2500);
        QVERIFY(readSpeed->isEnabled());

        QVERIFY(wave->stopRecording());
        QVERIFY(console->isOpen());
        QVERIFY(QMetaObject::invokeMethod(console, "onOpenClicked"));
        QVERIFY(!setSpeed->isEnabled());
        QVERIFY(!readSpeed->isEnabled());
        QVERIFY(!setPwm->isEnabled());
        QVERIFY(!setPid->isEnabled());
        QVERIFY(!readPid->isEnabled());
        QVERIFY(!setActuator->isEnabled());
        QVERIFY(!autoMode->isEnabled());
        const auto path = wave->bufferFileName();
        w.close();
        SampleArchive archive;
        QVERIFY(archive.open(path));
        QCOMPARE(archive.count(), 3);
#else
        QSKIP("伪终端测试使用 Linux PTY。");
#endif
    }
    void uartTerminalRendersFragmentedUtf8AndAnsi()
    {
        UartTerminal terminal;
        auto *view = terminal.findChild<QPlainTextEdit *>("uartTerminalView");
        terminal.setConnected(true);
        terminal.receive("\x1b[3");
        const auto utf8 = QStringLiteral("中文").toUtf8();
        terminal.receive("2m" + utf8.left(2));
        QVERIFY(view->toPlainText().isEmpty());
        terminal.receive(utf8.mid(2) + "\x1b[0m\r\nprogress 100%");
        QCOMPARE(view->toPlainText(), QStringLiteral("中文\nprogress 100%"));
        QTextCursor cursor(view->document());
        cursor.movePosition(QTextCursor::NextCharacter, QTextCursor::KeepAnchor);
        QCOMPARE(cursor.charFormat().foreground().color(), QColor(0x98c379));
        terminal.receive("\r10%\x1b[K\r\nabc\bZ");
        QCOMPARE(view->toPlainText(), QStringLiteral("中文\n10%\nabZ"));
        terminal.receive("\x1b]0;ignored title\a\x1b[2J> ");
        QCOMPARE(view->toPlainText(), QString("> "));

        QSignalSpy submitted(&terminal, &UartTerminal::inputReady);
        terminal.receive("\x1b[?1h");
        QTest::keyClick(view, Qt::Key_Up);
        terminal.receive("\x1b[?1l");
        QTest::keyClick(view, Qt::Key_Up);
        QCOMPARE(submitted.count(), 2);
        QCOMPARE(submitted[0][0].toByteArray(), QByteArray("\x1bOA"));
        QCOMPARE(submitted[1][0].toByteArray(), QByteArray("\x1b[A"));
        QTest::keyClick(view, Qt::Key_Left);
        QTest::keyClick(view, Qt::Key_Right);
        QCOMPARE(submitted[2][0].toByteArray(), QByteArray("\x1b[D"));
        QCOMPARE(submitted[3][0].toByteArray(), QByteArray("\x1b[C"));
        terminal.receive("\r\x1b[K> ab\x1b" "7");
        terminal.receive("c\x1b" "8");
        terminal.receive("\bZ");
        QCOMPARE(view->toPlainText(), QString("> aZc"));
        terminal.setConnected(false);
        QTest::keyClick(view, Qt::Key_C, Qt::ControlModifier);
        QCOMPARE(submitted.count(), 4);
        QVERIFY(view->toPlainText().startsWith("> "));
        terminal.setConnected(true);
        QVERIFY(view->toPlainText().isEmpty());
    }
    void completedExportStillBlocksUntilResultHandled()
    {
        WavePanel panel;
        panel.startRecording();
        panel.addData(0, {1, 2, 3, 4});
        QSignalSpy spy(&panel, &WavePanel::exportFinished);
        const auto first = m_dir.filePath("first.csv");
        const auto second = m_dir.filePath("second.csv");
        QVERIFY(panel.exportDataTo(first));
        // 让工作线程完成，但先不处理 GUI 的 finished 事件。
        QTest::qSleep(100);
        QVERIFY(!panel.exportDataTo(second));
        QTRY_COMPARE(spy.count(), 1);
        QVERIFY(spy.at(0).at(0).toBool());
        QCOMPARE(spy.at(0).at(1).toString(), first);
        QVERIFY(panel.exportDataTo(second));
        QTRY_COMPARE(spy.count(), 2);
        QCOMPARE(spy.at(1).at(1).toString(), second);
    }
    void commandHexValidationAndUtf8()
    {
        CommandBar command;
        auto *input = command.findChild<QLineEdit *>("commandInput");
        auto *format = command.findChild<QComboBox *>("sendFormatCombo");
        auto *ending = command.findChild<QComboBox *>("sendTerminatorCombo");
        auto *send = command.findChild<QPushButton *>("sendCommandButton");
        QSignalSpy spy(&command, &CommandBar::commandSubmitted);
        input->setText("offline");
        QVERIFY(!send->isEnabled());
        QMetaObject::invokeMethod(&command, "submit");
        QCOMPARE(spy.count(), 0);
        command.setConnected(true);
        input->setText(QString::fromUtf8("转速"));
        ending->setCurrentIndex(1);
        QMetaObject::invokeMethod(&command, "submit");
        QCOMPARE(spy.count(), 1);
        QCOMPARE(spy.at(0).at(0).toByteArray(), QString::fromUtf8("转速\n").toUtf8());
        command.acceptSubmission();
        format->setCurrentIndex(1);
        QVERIFY(!ending->isEnabled());
        for (const auto &invalid : {QStringLiteral("A"), QStringLiteral("GG"),
                                    QStringLiteral("0x01"), QStringLiteral("   ")})
        {
            input->setText(invalid);
            QVERIFY(!send->isEnabled());
            QMetaObject::invokeMethod(&command, "submit");
            QCOMPARE(spy.count(), 1);
        }
        input->setText("AA 55 00\tff");
        QVERIFY(send->isEnabled());
        QMetaObject::invokeMethod(&command, "submit");
        QCOMPARE(spy.count(), 2);
        QCOMPARE(spy.at(1).at(0).toByteArray(), QByteArray::fromHex("aa5500ff"));
        command.findChild<QCheckBox *>("keepCommandCheck")->setChecked(true);
        command.acceptSubmission();
        QCOMPARE(input->text(), QString("AA 55 00\tff"));
    }
    void presetsRestoreFormatWithoutSending()
    {
        CommandBar command;
        auto *input = command.findChild<QLineEdit *>("commandInput");
        command.findChild<QComboBox *>("sendFormatCombo")->setCurrentIndex(1);
        input->setText("AA 01");
        QVERIFY(command.savePreset(QString::fromUtf8("查询状态")));
        input->setText("AA 02");
        QVERIFY(command.savePreset(QString::fromUtf8("查询状态")));
        CommandBar restored;
        QSignalSpy spy(&restored, &CommandBar::commandSubmitted);
        auto *presets = restored.findChild<QComboBox *>("commandPresets");
        QCOMPARE(presets->count(), 2);
        presets->setCurrentIndex(1);
        QCOMPARE(spy.count(), 0);
        QVERIFY(restored.isHexMode());
        QCOMPARE(restored.findChild<QLineEdit *>("commandInput")->text(), QString("AA 02"));
        restored.setConnected(true);
        QMetaObject::invokeMethod(&restored, "submit");
        QCOMPARE(spy.count(), 1);
        QCOMPARE(spy.at(0).at(0).toByteArray(), QByteArray::fromHex("AA02"));
    }
    void commandHistoryRestoresModeAndDraft()
    {
        CommandBar command;
        command.setConnected(true);
        auto *input = command.findChild<QLineEdit *>("commandInput");
        auto *format = command.findChild<QComboBox *>("sendFormatCombo");
        auto *ending = command.findChild<QComboBox *>("sendTerminatorCombo");
        input->setText("status");
        ending->setCurrentIndex(1);
        command.acceptSubmission();
        format->setCurrentIndex(1);
        input->setText("FF 01");
        command.acceptSubmission();
        format->setCurrentIndex(0);
        ending->setCurrentIndex(3);
        input->setText("draft");
        QTest::keyClick(input, Qt::Key_Up);
        QCOMPARE(input->text(), QString("FF 01"));
        QVERIFY(command.isHexMode());
        QTest::keyClick(input, Qt::Key_Up);
        QCOMPARE(input->text(), QString("status"));
        QVERIFY(!command.isHexMode());
        QCOMPARE(ending->currentIndex(), 1);
        QTest::keyClick(input, Qt::Key_Down);
        QVERIFY(command.isHexMode());
        QTest::keyClick(input, Qt::Key_Down);
        QCOMPARE(input->text(), QString("draft"));
        QCOMPARE(ending->currentIndex(), 3);
        QVERIFY(!command.isHexMode());
    }
    void logFilteringFreezingAndExport()
    {
        LogPanel log;
        auto *view = log.findChild<QPlainTextEdit *>("logView");
        auto *search = log.findChild<QLineEdit *>("logSearch");
        auto *level = log.findChild<QComboBox *>("logLevelFilter");
        auto *channel = log.findChild<QComboBox *>("logChannelFilter");
        log.appendEntry(LogPanel::Level::Info, LogPanel::Channel::Receive, "alpha");
        log.appendEntry(LogPanel::Level::Error, LogPanel::Channel::System, "disk failed");
        log.appendEntry(LogPanel::Level::Warning, LogPanel::Channel::Transmit, "timeout");
        QTRY_COMPARE(view->document()->blockCount(), 3);
        search->setText("ALPHA");
        QTRY_VERIFY(view->toPlainText().contains("alpha") &&
                    !view->toPlainText().contains("disk failed"));
        search->clear();
        level->setCurrentIndex(1);
        QTRY_VERIFY(view->toPlainText().contains("disk failed") &&
                    !view->toPlainText().contains("alpha"));
        channel->setCurrentIndex(3);
        QTRY_VERIFY(!view->toPlainText().contains("timeout"));
        const auto filtered = m_dir.filePath("filtered-log.txt"),
                   all = m_dir.filePath("all-log.txt");
        QVERIFY(log.saveLogTo(filtered));
        QVERIFY(log.saveLogTo(all, false));
        QFile saved(filtered);
        QVERIFY(saved.open(QIODevice::ReadOnly));
        const auto text = saved.readAll();
        QVERIFY(text.contains("disk failed"));
        QVERIFY(!text.contains("alpha"));
        QFile full(all);
        QVERIFY(full.open(QIODevice::ReadOnly));
        QVERIFY(full.readAll().contains("alpha"));
        level->setCurrentIndex(0);
        channel->setCurrentIndex(0);
        QTRY_COMPARE(view->document()->blockCount(), 3);
        auto *freeze = log.findChild<QPushButton *>("freezeLogButton");
        freeze->setChecked(true);
        QTest::qWait(100);
        const auto before = view->toPlainText();
        log.append(LogPanel::Level::Info, "arrived while frozen");
        QTest::qWait(100);
        QCOMPARE(view->toPlainText(), before);
        const auto frozen = m_dir.filePath("frozen-log.txt"),
                   latest = m_dir.filePath("latest-log.txt");
        QVERIFY(log.saveLogTo(frozen));
        QVERIFY(log.saveLogTo(latest, false));
        QFile frozenFile(frozen), latestFile(latest);
        QVERIFY(frozenFile.open(QIODevice::ReadOnly));
        QVERIFY(latestFile.open(QIODevice::ReadOnly));
        QVERIFY(!frozenFile.readAll().contains("arrived while frozen"));
        QVERIFY(latestFile.readAll().contains("arrived while frozen"));
        freeze->setChecked(false);
        QTRY_VERIFY(view->toPlainText().contains("arrived while frozen"));
    }
    void logRetentionAndFrozenSnapshot()
    {
        LogPanel log;
        auto *view = log.findChild<QPlainTextEdit *>("logView");
        for (int i = 0; i < 2000; ++i)
            log.append(LogPanel::Level::Info,
                       QStringLiteral("entry%1").arg(i, 4, 10, QLatin1Char('0')));
        QTRY_COMPARE(view->document()->blockCount(), 2000);
        QVERIFY(view->toPlainText().contains("entry0000"));
        auto *freeze = log.findChild<QPushButton *>("freezeLogButton");
        freeze->setChecked(true);
        for (int i = 2000; i < 2050; ++i)
            log.append(LogPanel::Level::Info, QStringLiteral("entry%1").arg(i));
        QTest::qWait(100);
        QVERIFY(view->toPlainText().contains("entry0000"));
        QVERIFY(!view->toPlainText().contains("entry2049"));
        freeze->setChecked(false);
        QTRY_VERIFY(view->toPlainText().contains("entry2049"));
        QVERIFY(!view->toPlainText().contains("entry0000"));
        QCOMPARE(view->document()->blockCount(), 2000);
        for (int i = 2050; i < 2100; ++i)
            log.append(LogPanel::Level::Info, QStringLiteral("entry%1").arg(i));
        QTRY_VERIFY(view->toPlainText().contains("entry2099"));
        QVERIFY(!view->toPlainText().contains("entry0050"));
        QCOMPARE(view->document()->blockCount(), 2000);
    }
    void rawHexLoggingDoesNotLimitAcquisition()
    {
        MainWindow w;
        auto *console = w.findChild<SerialPanel *>("consoleUartPanel");
        auto *wave = w.findChild<WavePanel *>();
        wave->startRecording();
        auto *log = w.findChild<LogPanel *>();
        auto *mode = log->findChild<QComboBox *>("receiveLogMode");
        auto *view = log->findChild<QPlainTextEdit *>("logView");
        mode->setCurrentIndex(1);
        QByteArray batch;
        for (int i = 0; i < 1000; ++i)
            batch += frame();
        for (int i = 0; i < 1000; ++i)
            appendSample(wave);
        console->dataReceived(batch);
        QCOMPARE(wave->sampleCount(), 1000);
        QTRY_VERIFY(view->toPlainText().contains("FF CD CC CC 3D"));
        QTRY_VERIFY(view->toPlainText().contains(QString::fromUtf8("显示限速")));
        mode->setCurrentIndex(2);
        QTest::qWait(100);
        const auto before = view->toPlainText();
        appendSample(wave);
        console->dataReceived(frame());
        QCOMPARE(wave->sampleCount(), 1001);
        QTest::qWait(180);
        QCOMPARE(view->toPlainText(), before);
        mode->setCurrentIndex(0);
        console->dataReceived("split ");
        console->dataReceived("text\n");
        QTRY_VERIFY(view->toPlainText().contains("split text"));
        const auto utf8 = QString::fromUtf8("中文").toUtf8();
        console->dataReceived(utf8.left(1));
        QTest::qWait(240);
        QVERIFY(!view->toPlainText().contains(QChar(0xfffd)));
        console->dataReceived(utf8.mid(1));
        QTRY_VERIFY(view->toPlainText().contains(QString::fromUtf8("中文")));
        console->dataReceived("save pending text");
        const auto logPath = m_dir.filePath("pending-log.txt");
        QVERIFY(log->saveLogTo(logPath));
        QFile output(logPath);
        QVERIFY(output.open(QIODevice::ReadOnly));
        QVERIFY(output.readAll().contains("save pending text"));
        w.close();
    }
    void deviceIdentityAndHotplugSelection()
    {
        const SerialDevice target{"ttyUSB0", "USB UART", "unique-A", 0x1234, 0x5678};
        const SerialDevice moved{"ttyUSB2", "USB UART", "unique-A", 0x1234, 0x5678};
        const SerialDevice other{"ttyUSB0", "USB UART", "unique-B", 0x1234, 0x5678};
        QCOMPARE(SerialPanel::matchingPort({other, moved}, target), QString("ttyUSB2"));
        QVERIFY(SerialPanel::matchingPort({other}, target).isEmpty());
        auto duplicate = moved;
        duplicate.port = "ttyUSB3";
        QVERIFY(SerialPanel::matchingPort({moved, duplicate}, target).isEmpty());
        duplicate.serialNumber.clear();
        auto noSerial = target;
        noSerial.serialNumber.clear();
        QVERIFY(SerialPanel::matchingPort({duplicate}, noSerial).isEmpty());
        duplicate.port = target.port;
        QCOMPARE(SerialPanel::matchingPort({duplicate}, noSerial), target.port);
        duplicate.vendor = 0xffff;
        QVERIFY(SerialPanel::matchingPort({duplicate}, noSerial).isEmpty());

        QSettings().remove("serial/port");
        QSettings().remove("serial/deviceSerial");
        QList<SerialDevice> inventory{target, moved};
        SerialPanel panel(nullptr, [&] { return inventory; });
        auto *ports = panel.findChild<QComboBox *>("serialPortCombo");
        QCOMPARE(ports->currentData().toString(), target.port);
        inventory = {moved};
        QVERIFY(QMetaObject::invokeMethod(&panel, "pollPorts"));
        QCOMPARE(ports->count(), 1);
        QCOMPARE(ports->currentIndex(), -1); // 消失后不默认切到另一块板子
        inventory = {target, other};
        QVERIFY(QMetaObject::invokeMethod(&panel, "pollPorts"));
        QCOMPARE(ports->count(), 2);
        QVERIFY(!panel.isOpen()); // 自动刷新不代表自动连接
    }
    void reconnectUsesOriginalDeviceAndCanBeCancelled()
    {
#ifdef Q_OS_LINUX
        const int firstMaster = posix_openpt(O_RDWR | O_NOCTTY | O_NONBLOCK);
        const int secondMaster = posix_openpt(O_RDWR | O_NOCTTY | O_NONBLOCK);
        QVERIFY(firstMaster >= 0 && secondMaster >= 0);
        auto cleanup = qScopeGuard([&] { ::close(firstMaster); ::close(secondMaster); });
        QCOMPARE(grantpt(firstMaster), 0);
        QCOMPARE(unlockpt(firstMaster), 0);
        QCOMPARE(grantpt(secondMaster), 0);
        QCOMPARE(unlockpt(secondMaster), 0);
        const auto firstPort = QString::fromLocal8Bit(ptsname(firstMaster));
        const auto secondPort = QString::fromLocal8Bit(ptsname(secondMaster));
        QList<SerialDevice> inventory{{firstPort, "Board", "board-A", 1, 2}};
        SerialPanel panel(nullptr, [&] { return inventory; });
        auto *combo = panel.findChild<QComboBox *>("serialPortCombo");
        combo->setCurrentIndex(0);
        auto *automatic = panel.findChild<QCheckBox *>("autoReconnectCheck");
        automatic->setChecked(true);
        QSignalSpy connections(&panel, &SerialPanel::connectionChanged);
        QVERIFY(QMetaObject::invokeMethod(&panel, "onOpenClicked"));
        QVERIFY(panel.isOpen());
        // 使用真实 QSerialPort，注入资源消失通知与可枚举设备列表。
        QVERIFY(QMetaObject::invokeMethod(&panel, "onErrorOccurred",
            Q_ARG(QSerialPort::SerialPortError, QSerialPort::ResourceError)));
        QVERIFY(!panel.isOpen());
        QVERIFY(panel.isWaitingForReconnect());
        inventory = {{secondPort, "Other board", "board-B", 1, 2}};
        QVERIFY(QMetaObject::invokeMethod(&panel, "pollPorts"));
        QVERIFY(!panel.isOpen());
        inventory = {{secondPort, "Board", "board-A", 1, 2}};
        QVERIFY(QMetaObject::invokeMethod(&panel, "pollPorts"));
        QVERIFY(panel.isOpen());
        QVERIFY(!panel.isWaitingForReconnect());
        QCOMPARE(connections.count(), 3);
        QCOMPARE(combo->currentData().toString(), secondPort);
        const QByteArray command("status\n");
        QCOMPARE(panel.sendData(command), qint64(command.size()));
        QByteArray received;
        auto readCommand = [&]
        {
            char bytes[128];
            const auto count = ::read(secondMaster, bytes, sizeof(bytes));
            if (count > 0) received.append(bytes, count);
            return received == command;
        };
        QTRY_VERIFY(readCommand());
        QVERIFY(QMetaObject::invokeMethod(&panel, "onOpenClicked"));
        QVERIFY(!panel.isWaitingForReconnect()); // 手动断开不重连
        QVERIFY(QMetaObject::invokeMethod(&panel, "pollPorts"));
        QVERIFY(!panel.isOpen());
        QVERIFY(QMetaObject::invokeMethod(&panel, "onOpenClicked"));
        QVERIFY(panel.isOpen());
        QVERIFY(QMetaObject::invokeMethod(&panel, "onErrorOccurred",
            Q_ARG(QSerialPort::SerialPortError, QSerialPort::ResourceError)));
        QVERIFY(panel.isWaitingForReconnect());
        QVERIFY(QMetaObject::invokeMethod(&panel, "onOpenClicked"));
        QVERIFY(!panel.isWaitingForReconnect());
        QVERIFY(QMetaObject::invokeMethod(&panel, "pollPorts"));
        QVERIFY(!panel.isOpen());
        QVERIFY(QMetaObject::invokeMethod(&panel, "onOpenClicked"));
        QVERIFY(QMetaObject::invokeMethod(&panel, "onErrorOccurred",
            Q_ARG(QSerialPort::SerialPortError, QSerialPort::ResourceError)));
        automatic->setChecked(false);
        QVERIFY(!panel.isWaitingForReconnect());
#else
        QSKIP("重连串口测试使用 Linux PTY。");
#endif
    }
    void channelSettingsPersistAndDoNotFilterRecording()
    {
        {
            WavePanel panel;
            panel.startRecording();
            panel.addData(0, {5, 10000, 100, 200});
            panel.addData(1, {6, 11000, 150, 200});
            auto *quality = panel.findChild<QCustomPlot *>("qualityPlot");
            panel.setChannelVisible(1, false);
            panel.setChannelColor(0, QColor("#abcdef"));
            QVERIFY(QMetaObject::invokeMethod(&panel, "onReplotTimeout"));
            QVERIFY(quality->yAxis->range().upper < 20); // 隐藏极大值不参与自动缩放
            QVERIFY(!panel.setFixedYRange(0, 10, 5));
            QVERIFY(!panel.setFixedYRange(3, 0, 1));
            QVERIFY(!panel.setFixedYRange(0, qQNaN(), 10));
            QVERIFY(panel.setFixedYRange(0, 0, 100));
            QVERIFY(panel.setFixedYRange(1, 0, 3000));
            panel.addData(2, {7, 12000, 170, 200});
            QVERIFY(QMetaObject::invokeMethod(&panel, "onReplotTimeout"));
            QCOMPARE(quality->yAxis->range().lower, 0.0);
            QCOMPARE(quality->yAxis->range().upper, 100.0);
            QCOMPARE(panel.sampleCount(), 3);
            QVERIFY(panel.stopRecording());
            SampleArchive archive;
            QVERIFY(archive.open(panel.bufferFileName()));
            QVector<double> impurity;
            QVERIFY(archive.forEachSample([&](double, const double *v)
                { impurity.append(v[1]); return true; }));
            QCOMPARE(impurity, QVector<double>({10000, 11000, 12000}));
        }
        WavePanel restored;
        auto *quality = restored.findChild<QCustomPlot *>("qualityPlot");
        QVERIFY(!quality->graph(1)->visible());
        QCOMPARE(quality->graph(0)->pen().color(), QColor("#abcdef"));
        QCOMPARE(quality->yAxis->range().upper, 100.0);
        QCOMPARE(quality->yAxis->range().lower, 0.0);
        restored.setChannelVisible(1, true);
        QVERIFY(quality->graph(1)->visible());
    }
    void eventPersistenceRecoveryAndSaveAs()
    {
        const auto session = m_dir.filePath("events.swave");
        const auto start = QDateTime::currentDateTimeUtc();
        SessionEvents events;
        events.begin(session, start);
        QVERIFY(events.append(0, "record_start", "开始"));
        QVERIFY(events.append(1.25, "command", "rpm 1500\r\n"));
        QVERIFY(events.append(2, "note", "实验一\n第二行"));
        QVERIFY(!events.hasPending());
        SessionEvents loaded;
        QVERIFY(loaded.load(session, start));
        QCOMPARE(loaded.entries().size(), 3);
        QCOMPARE(loaded.entries()[1].time, 1.25);
        QCOMPARE(loaded.entries()[2].message, QString::fromUtf8("实验一\n第二行"));
        QVERIFY(!loaded.append(3, "note", "readonly"));
        QFile file(SessionEvents::fileName(session));
        QVERIFY(file.open(QIODevice::Append));
        QVERIFY(file.write("{\"time_s\":3") > 0);
        file.close();
        QVERIFY(loaded.load(session, start));
        QVERIFY(loaded.ignoredTail());
        QCOMPARE(loaded.entries().size(), 3);
        QVERIFY(!loaded.load(session, start.addSecs(1))); // 同名文件不能串会话
        QCOMPARE(loaded.entries().size(), 0);

        const auto destination = m_dir.filePath("event-copy.swave");
        QVERIFY(events.relocate(destination));
        QVERIFY(loaded.load(destination, start));
        QCOMPARE(loaded.entries().size(), 3);
        QVERIFY(events.append(3, "disconnect", "拔出"));
        QVERIFY(loaded.load(destination, start));
        QCOMPARE(loaded.entries().size(), 4);
        QVERIFY(loaded.load(m_dir.filePath("legacy-no-events.swave"), start));
        QCOMPARE(loaded.entries().size(), 0);
    }
    void eventWriteFailureCanBeRecovered()
    {
        const auto start = QDateTime::currentDateTimeUtc();
        const auto session = m_dir.filePath("event-failure.swave");
        SessionEvents events;
        events.begin(session, start);
        QVERIFY(events.append(0, "note", "first"));
        // 文件被外部移走：追加失败必须保留内存里的事件，供另存恢复。
        const auto backup = SessionEvents::fileName(session) + ".moved";
        QVERIFY(QFile::rename(SessionEvents::fileName(session), backup));
        QVERIFY(!events.append(1, "note", "pending"));
        QVERIFY(events.hasPending());
        QCOMPARE(events.entries().size(), 2);
        const auto recovered = m_dir.filePath("event-recovery.swave");
        QVERIFY(events.relocate(recovered));
        QVERIFY(!events.hasPending());
        SessionEvents loaded;
        QVERIFY(loaded.load(recovered, start));
        QCOMPARE(loaded.entries().size(), 2);
        QCOMPARE(loaded.entries().back().message, QString("pending"));
        QFile original(backup);
        QVERIFY(original.open(QIODevice::ReadOnly));
        QVERIFY(!original.readAll().contains("pending"));
    }
    void partialEventWriteIsRetriedWithoutDuplicates()
    {
#ifdef Q_OS_LINUX
        const auto session = m_dir.filePath("partial-event.swave");
        const auto start = QDateTime::currentDateTimeUtc();
        SessionEvents events;
        events.begin(session, start);
        QVERIFY(events.append(0, "note", "first"));
        struct rlimit originalLimit;
        QCOMPARE(getrlimit(RLIMIT_FSIZE, &originalLimit), 0);
        const auto oldHandler = ::signal(SIGXFSZ, SIG_IGN);
        {
            auto restore = qScopeGuard([&]
            {
                setrlimit(RLIMIT_FSIZE, &originalLimit);
                ::signal(SIGXFSZ, oldHandler);
            });
            struct rlimit limit = originalLimit;
            limit.rlim_cur = QFileInfo(SessionEvents::fileName(session)).size() + 30;
            QCOMPARE(setrlimit(RLIMIT_FSIZE, &limit), 0);
            QVERIFY(!events.append(1, "note", QString(1024, 'x')));
            QVERIFY(events.hasPending());
        }
        QVERIFY(events.append(2, "note", "after retry"));
        QVERIFY(!events.hasPending());
        SessionEvents loaded;
        QVERIFY(loaded.load(session, start));
        QCOMPARE(loaded.entries().size(), 3);
        QCOMPARE(loaded.entries()[1].message, QString(1024, 'x'));
        QCOMPARE(loaded.entries()[2].message, QString("after retry"));
#else
        QSKIP("部分写入测试使用 Linux 文件大小限制。");
#endif
    }
    void waveformSaveAsKeepsEventsAfterPartialFailure()
    {
        WavePanel panel;
        panel.startRecording();
        panel.addData(0, {1, 2, 3, 4});
        QVERIFY(panel.addSessionEvent("note", "must keep"));
        const auto original = panel.bufferFileName();
        const auto partial = m_dir.filePath("partial-copy.swave");
        QVERIFY(QDir().mkpath(SessionEvents::fileName(partial))); // 阻止写入配套文件
        QSignalSpy failures(&panel, &WavePanel::storageFailed);
        QVERIFY(!panel.saveSessionAs(partial));
        QCOMPARE(panel.bufferFileName(), partial); // 波形文件已成功切换
        QVERIFY(panel.hasStorageError());
        QVERIFY(!panel.isRecording());
        QCOMPARE(failures.count(), 1);
        QCOMPARE(panel.sessionEvents().size(), 2);
        QVERIFY(!panel.flushRecording());
        const auto recovered = m_dir.filePath("whole-recovery.swave");
        QVERIFY(panel.saveSessionAs(recovered));
        QVERIFY(!panel.hasStorageError());
        SessionEvents events;
        QVERIFY(events.load(recovered, panel.startedAt()));
        QCOMPARE(events.entries().size(), 2);
        QCOMPARE(events.entries().back().message, QString("must keep"));
        SampleArchive archive;
        QVERIFY(archive.open(recovered));
        QCOMPARE(archive.count(), 1);
        QVERIFY(QFile::exists(original));
        QVERIFY(QFile::exists(SessionEvents::fileName(original)));
    }
    void channelDialogValidationCancelAndDefaults()
    {
        WavePanel panel;
        panel.resize(1200, 750);
        panel.show();
        auto *plot = panel.findChild<QCustomPlot *>("qualityPlot");
        bool invalidKeptOpen = false;
        QTimer::singleShot(0, &panel, [&]
        {
            auto *dialog = qobject_cast<QDialog *>(QApplication::activeModalWidget());
            if (!dialog) return;
            auto *automatic = dialog->findChild<QCheckBox *>("autoYAxisCheck");
            automatic->setChecked(false);
            dialog->findChild<QDoubleSpinBox *>("plot0Limit0")->setValue(100);
            dialog->findChild<QDoubleSpinBox *>("plot0Limit1")->setValue(50);
            auto *buttons = dialog->findChild<QDialogButtonBox *>();
            buttons->button(QDialogButtonBox::Ok)->click();
            invalidKeptOpen = dialog->isVisible();
            dialog->findChild<QCheckBox *>("channel0VisibleCheck")->setChecked(false);
            buttons->button(QDialogButtonBox::Cancel)->click();
        });
        panel.configureChannels();
        QVERIFY(invalidKeptOpen);
        QVERIFY(plot->graph(0)->visible()); // 取消不应用任何修改
        panel.setChannelVisible(0, false);
        panel.setChannelColor(0, QColor("#abcdef"));
        QVERIFY(panel.setFixedYRange(0, 0, 100));
        QTimer::singleShot(0, &panel, [&]
        {
            auto *dialog = qobject_cast<QDialog *>(QApplication::activeModalWidget());
            if (!dialog) return;
            auto *buttons = dialog->findChild<QDialogButtonBox *>();
            buttons->button(QDialogButtonBox::RestoreDefaults)->click();
            const auto screenshot = qEnvironmentVariable("SERIAL_WAVE_SCREENSHOT");
            if (!screenshot.isEmpty()) dialog->grab().save(screenshot + ".channels.png");
            buttons->button(QDialogButtonBox::Ok)->click();
        });
        panel.configureChannels();
        QVERIFY(plot->graph(0)->visible());
        QCOMPARE(plot->graph(0)->pen().color(), QColor(70, 220, 150));
        QCOMPARE(plot->yAxis->range().upper, 20.0);
    }
    void sessionEventsFollowOperationsAndReplay()
    {
        MainWindow window;
        auto *sensor = window.findChild<CanPanel *>("canConfigPanel");
        auto *wave = window.findChild<WavePanel *>();
        wave->startRecording();
        sensor->connectionChanged(true);
        appendSample(wave);
        QTest::qWait(10);
        QVERIFY(wave->addSessionEvent("note", "第一次实验"));
        const auto noteTime = wave->sessionEvents().back().time;
        appendSample(wave);
        QVERIFY(wave->lastTime() >= noteTime); // 事件与采样共用会话时钟
        QVERIFY(wave->lastTime() - noteTime < .05);
        sensor->connectionChanged(false);
        QCOMPARE(wave->sessionEvents().size(), 5);
        const auto original = wave->bufferFileName();
        const auto copy = m_dir.filePath("gui-events-copy.swave");
        QVERIFY(wave->saveSessionAs(copy));
        QVERIFY(QFile::exists(SessionEvents::fileName(copy)));
        QVERIFY(QFile::exists(SessionEvents::fileName(original)));
        SessionEvents events;
        QVERIFY(events.load(copy, wave->startedAt()));
        QCOMPARE(events.entries().size(), 5);
        QVERIFY(wave->openSession(copy));
        QCOMPARE(wave->sessionEvents().size(), 5);
        QVERIFY(!wave->addSessionEvent("note", "readonly"));
        QVERIFY(!wave->findChild<QPushButton *>("addSessionNoteButton")->isEnabled());
        wave->showEvents();
        auto *table = wave->findChild<QTableView *>("sessionEventsTable");
        QVERIFY(table);
        QCOMPARE(table->model()->rowCount(), 5);
        const auto screenshot = qEnvironmentVariable("SERIAL_WAVE_SCREENSHOT");
        if (!screenshot.isEmpty()) QVERIFY(table->window()->grab().save(screenshot + ".events.png"));
        QVERIFY(QMetaObject::invokeMethod(table, "doubleClicked",
            Q_ARG(QModelIndex, table->model()->index(2, 0))));
        QTRY_VERIFY(wave->findChild<QCustomPlot *>("qualityPlot")->graph(0)->dataCount() > 0);
        QVERIFY(QMetaObject::invokeMethod(wave, "onReplotTimeout"));
        int visibleMarkers = 0;
        auto *plot = wave->findChild<QCustomPlot *>("qualityPlot");
        for (int i = 0; i < plot->itemCount(); ++i)
            if (dynamic_cast<QCPItemLine *>(plot->item(i)) && plot->item(i)->visible())
                ++visibleMarkers;
        QVERIFY(visibleMarkers >= 5);
        wave->clearData();
        QCOMPARE(table->model()->rowCount(), 1); // 新会话只保留自己的开始事件
        QCOMPARE(wave->sessionEvents().size(), 1);
        window.close();
    }
    void actuatorFramesSupportFragmentationAndLegacyFallback()
    {
        const auto packet = actuatorFrame(42.5, ActuatorState::Retracting);
        QCOMPARE(packet.size(), 23);
        for (int cut = 1; cut < packet.size(); ++cut)
        {
            ProtocolParser parser;
            TelemetrySample sample;
            parser.setFrameHandler([&](const auto &value) { sample = value; });
            parser.feed(packet.left(cut));
            QCOMPARE(parser.frameCount(), 0);
            parser.feed(packet.mid(cut));
            QCOMPARE(parser.frameCount(), 1);
            QCOMPARE(sample.actuatorPosition, 42.5);
            QCOMPARE(sample.actuatorState, ActuatorState::Retracting);
            QVERIFY(qAbs(sample.crushRate - 10) < 1e-5);
        }
        ProtocolParser parser;
        QVector<TelemetrySample> samples;
        MachineStatus status;
        parser.setFrameHandler([&](const auto &sample) { samples.append(sample); });
        parser.setStatusHandler([&](const auto &s) { status = s; });
        parser.feed(frame() + packet + frame());
        QCOMPARE(samples.size(), 3);
        QVERIFY(qIsNaN(samples[0].actuatorPosition));
        QCOMPARE(samples[1].values()[4], 42.5);
        QCOMPARE(samples[1].values()[5], double(ActuatorState::Retracting));
        QVERIFY(qIsNaN(samples[2].actuatorPosition));
        QVERIFY(qIsNaN(status.actuatorPosition)); // 旧帧不能冒充最新的推杆反馈
        parser.feed(actuatorFrame(0, ActuatorState::FullyRetracted));
        QCOMPARE(status.actuatorPosition, 0.0);
        parser.feed(actuatorFrame(100, ActuatorState::FullyExtended));
        QCOMPARE(status.actuatorPosition, 100.0);
        const auto count = parser.frameCount();
        parser.feed(actuatorFrame(-1) + actuatorFrame(101) + actuatorFrame(qQNaN()) +
                    actuatorFrame(50, ActuatorState(99)));
        QCOMPARE(parser.frameCount(), count);
        QVERIFY(parser.errorCount() >= 4);
        parser.feed(actuatorFrame(30, ActuatorState::Fault));
        QCOMPARE(parser.frameCount(), count + 1);
        QCOMPARE(status.actuatorState, ActuatorState::Fault);
        parser.resetSession();
        parser.feed(frame());
        QVERIFY(qIsNaN(status.actuatorPosition));
    }
    void actuatorPositionAndAutoModeHaveIndependentFreshness()
    {
        StatusPanel panel;
        panel.setConnected(true);
        auto *position = panel.findChild<QLabel *>("actuatorPositionValue");
        auto *state = panel.findChild<QLabel *>("autoControlStateValue");
        auto *progress = panel.findChild<QProgressBar *>("actuatorProgress");
        QCOMPARE(state->text(), QString("状态未知"));
        MachineStatus status;
        status.actuatorPosition = 42.5;
        panel.updateStatus(status);
        QCOMPARE(position->text(), QString("42.5 %"));
        QCOMPARE(progress->value(), 425);
        QCOMPARE(state->text(), QString("状态未知"));
        QVERIFY(!panel.updateAutoMode(false));
        QCOMPARE(state->text(), QString("手动模式"));
        QVERIFY(panel.updateAutoMode(true));
        QCOMPARE(state->text(), QString("自动模式"));
        QTest::qWait(2050);
        panel.updateStatus(status);
        QVERIFY(progress->isEnabled());
        QCOMPARE(state->text(), QString("状态未知"));
        panel.setConnected(false);
        QCOMPARE(state->text(), QString("未连接"));
        panel.setConnected(true);
        QCOMPARE(position->text(), QString("--"));
        QCOMPARE(state->text(), QString("状态未知"));
        panel.setReplayMode(true);
        QCOMPARE(state->text(), QString("历史回看"));
    }
    void actuatorArchiveExportAndHistoryRemainCompatible()
    {
        const auto directory = m_dir.filePath("actuator-archives");
        QVERIFY(QDir().mkpath(directory));
        const auto legacy = createTestSession(directory, "legacy");
        QVERIFY(!legacy.isEmpty());
        const auto current = createTestSession(directory, "extended", sampleChannelCount);
        QVERIFY(!current.isEmpty());
        SampleArchive archive;
        QVERIFY(archive.open(current));
        QCOMPARE(archive.channelCount(), sampleChannelCount);
        QVERIFY(archive.open(legacy));
        QCOMPARE(archive.channelCount(), 4);
        auto cancelled = std::make_shared<std::atomic_bool>(false);
        const auto oldView = readSessionView(legacy, 0, 10, cancelled);
        QCOMPARE(oldView.count, 1);
        QVERIFY(qIsNaN(oldView.points[0].values[4]));
        QCOMPARE(oldView.stats[4].count, 0);
        const auto newView = readSessionView(current, 0, 10, cancelled);
        QCOMPARE(newView.points[0].values[4], 42.5);
        QCOMPARE(newView.stats[4].count, 1);
        auto exportState = std::make_shared<ExportState>();
        exportState->total = 1;
        const auto json = QDir(directory).filePath("actuator.json");
        QVERIFY(exportSession(current, json, exportState).ok);
        QFile result(json);
        QVERIFY(result.open(QIODevice::ReadOnly));
        const auto object = QJsonDocument::fromJson(result.readAll()).object();
        QCOMPARE(object.value("version").toInt(), 2);
        const auto sample = object.value("samples").toArray()[0].toObject();
        QCOMPARE(sample.value("actuator_position_pct").toDouble(), 42.5);
        QCOMPARE(sample.value("actuator_state").toInt(), int(ActuatorState::Extending));

        WavePanel panel;
        QVERIFY(panel.openSession(legacy));
        auto *plot = panel.findChild<QCustomPlot *>("actuatorPlot");
        QVERIFY(plot);
        QCOMPARE(plot->graphCount(), 1);
        QTRY_VERIFY(plot->graph(0)->dataCount() > 0);
        QVERIFY(qIsNaN(plot->graph(0)->data()->constBegin()->value));
        QVERIFY(panel.openSession(current));
        QTRY_VERIFY(plot->graph(0)->dataCount() > 0 &&
                    qIsFinite(plot->graph(0)->data()->constBegin()->value));
        QCOMPARE(plot->graph(0)->data()->constBegin()->value, 42.5);
        QCOMPARE(plot->yAxis->range().lower, 0.0);
        QCOMPARE(plot->yAxis->range().upper, 100.0);
        plot->xAxis->setRange(-1, 1);
        QCOMPARE(plot->xAxis->range().lower, 0.0);
        QCOMPARE(panel.findChild<QCustomPlot *>("speedPlot")->xAxis->range().upper,
                 plot->xAxis->range().upper);
        panel.clearData();
        panel.addData(0, {1, 2, 3, 4, 65, double(ActuatorState::Stopped)});
        QVERIFY(panel.stopRecording());
        QVERIFY(archive.open(panel.bufferFileName()));
        QCOMPARE(archive.channelCount(), sampleChannelCount); // 回看旧文件后新记录仍用新格式
    }
    void missingActuatorSamplesDoNotPoisonStatistics()
    {
        const auto path = m_dir.filePath("actuator-missing.swave");
        SampleArchive archive(sampleChannelCount);
        QVERIFY(archive.create(path));
        double values[] = {1, 2, 3, 4, qQNaN(), qQNaN()};
        QVERIFY(archive.append(0, values));
        values[4] = 20; values[5] = 1;
        QVERIFY(archive.append(1, values));
        values[4] = 80; values[5] = 2;
        QVERIFY(archive.append(2, values));
        values[4] = qQNaN(); values[5] = qQNaN();
        QVERIFY(archive.append(3, values));
        QVERIFY(archive.flush());
        const auto view = readSessionView(path, 0, 10, std::make_shared<std::atomic_bool>(false));
        QCOMPARE(view.count, 4);
        QCOMPARE(view.stats[4].count, 2);
        QCOMPARE(view.stats[4].min, 20.0);
        QCOMPARE(view.stats[4].max, 80.0);
        QCOMPARE(view.stats[4].mean, 50.0);
        auto state = std::make_shared<ExportState>();
        state->total = 4;
        const auto json = m_dir.filePath("actuator-missing.json");
        QVERIFY(exportSession(path, json, state).ok);
        QFile file(json);
        QVERIFY(file.open(QIODevice::ReadOnly));
        const auto samples = QJsonDocument::fromJson(file.readAll()).object().value("samples").toArray();
        QVERIFY(samples[0].toObject().value("actuator_position_pct").isNull());
        QCOMPARE(samples[1].toObject().value("actuator_position_pct").toDouble(), 20.0);
    }
    void cleanupOnlyDeletesConfirmedHistory()
    {
        const auto directory = m_dir.filePath("cleanup");
        QVERIFY(QDir().mkpath(directory));
        const auto active = createTestSession(directory, "active");
        const auto old = createTestSession(directory, "old");
        const auto changing = createTestSession(directory, "changing");
        QVERIFY(!active.isEmpty() && !old.isEmpty() && !changing.isEmpty());
        QFile unrelated(QDir(directory).filePath("export.csv"));
        QVERIFY(unrelated.open(QIODevice::WriteOnly));
        unrelated.write("keep"); unrelated.close();
        QFile unknown(QDir(directory).filePath("unknown.swave"));
        QVERIFY(unknown.open(QIODevice::WriteOnly)); unknown.write("not our archive"); unknown.close();
        const auto plan = planSessionCleanup(directory, {active});
        QCOMPARE(plan.sessions, 2);
        QCOMPARE(plan.protectedSessions, 1);
        QCOMPARE(plan.files.size(), 4);
        const auto createdLater = createTestSession(directory, "later");
        QFile modified(changing);
        QVERIFY(modified.open(QIODevice::Append)); modified.write("changed"); modified.close();
        const auto result = executeSessionCleanup(plan, {active});
        QCOMPARE(result.sessionsRemoved, 1);
        QCOMPARE(result.filesRemoved, 2);
        QVERIFY(!QFile::exists(old));
        QVERIFY(!QFile::exists(SessionEvents::fileName(old)));
        QVERIFY(QFile::exists(changing));
        QVERIFY(QFile::exists(SessionEvents::fileName(changing)));
        QVERIFY(QFile::exists(active));
        QVERIFY(QFile::exists(createdLater));
        QVERIFY(QFile::exists(unrelated.fileName()));
        QVERIFY(QFile::exists(unknown.fileName()));
        QVERIFY(!result.errors.isEmpty());
    }
    void cleanupRechecksProtectionAndSkipsSymlinks()
    {
        const auto directory = m_dir.filePath("cleanup-protection");
        const auto outside = m_dir.filePath("outside");
        QVERIFY(QDir().mkpath(directory)); QVERIFY(QDir().mkpath(outside));
        const auto session = createTestSession(directory, "newly-active");
        const auto foreign = createTestSession(outside, "foreign");
#ifdef Q_OS_LINUX
        const auto link = QDir(directory).filePath("link.swave");
        QVERIFY(QFile::link(foreign, link));
        QVERIFY(QFileInfo(link).isSymLink());
#endif
        const auto plan = planSessionCleanup(directory, {});
        QCOMPARE(plan.sessions, 1);
        const auto result = executeSessionCleanup(plan, {session});
        QCOMPARE(result.sessionsRemoved, 0);
        QVERIFY(QFile::exists(session));
        QVERIFY(QFile::exists(foreign));
    }
    void cleanupDialogRequiresExplicitConfirmation()
    {
        const auto directory = m_dir.filePath("cleanup-ui");
        QVERIFY(QDir().mkpath(directory));
        const auto previous = QSettings().value("recording/directory");
        QSettings().setValue("recording/directory", directory);
        auto restore = qScopeGuard([&] { QSettings().setValue("recording/directory", previous); });
        const auto old = createTestSession(directory, "old-ui");
        WavePanel panel;
        panel.startRecording();
        const auto active = panel.bufferFileName();
        bool cancellationWasDefault = false;
        QTimer::singleShot(0, &panel, [&]
        {
            auto *box = qobject_cast<QMessageBox *>(QApplication::activeModalWidget());
            if (!box) return;
            cancellationWasDefault = box->objectName() == "sessionCleanupConfirmation" &&
                box->defaultButton() == box->button(QMessageBox::Cancel);
            box->button(QMessageBox::Cancel)->click();
        });
        panel.clearSavedSessions();
        QVERIFY(cancellationWasDefault);
        QVERIFY(QFile::exists(old));
        QVERIFY(QFile::exists(active));
        QTimer::singleShot(0, &panel, [&]
        {
            auto *box = qobject_cast<QMessageBox *>(QApplication::activeModalWidget());
            if (!box) return;
            QTimer::singleShot(0, &panel, []
            {
                auto *summary = qobject_cast<QMessageBox *>(QApplication::activeModalWidget());
                if (summary) summary->accept();
            });
            box->button(QMessageBox::Yes)->click();
        });
        panel.clearSavedSessions();
        QVERIFY(!QFile::exists(old));
        QVERIFY(!QFile::exists(SessionEvents::fileName(old)));
        QVERIFY(QFile::exists(active));
        QVERIFY(QFile::exists(SessionEvents::fileName(active)));
        QVERIFY(panel.isRecording());
    }
    void cleanupProtectsPendingExportFromPreviousSession()
    {
        const auto directory = m_dir.filePath("cleanup-pending-export");
        QVERIFY(QDir().mkpath(directory));
        const auto previous = QSettings().value("recording/directory");
        QSettings().setValue("recording/directory", directory);
        auto restore = qScopeGuard([&] { QSettings().setValue("recording/directory", previous); });
        const auto old = createTestSession(directory, "old");
        WavePanel panel;
        panel.startRecording();
        panel.addData(0, {1, 2, 3, 4});
        const auto exporting = panel.bufferFileName();
        QSignalSpy completed(&panel, &WavePanel::exportFinished);
        QVERIFY(panel.exportDataTo(QDir(directory).filePath("keep.csv")));
        panel.clearData();
        const auto active = panel.bufferFileName();
        bool onlyOldWasListed = false;
        QTimer::singleShot(0, &panel, [&]
        {
            auto *box = qobject_cast<QMessageBox *>(QApplication::activeModalWidget());
            if (!box) return;
            onlyOldWasListed = box->text().contains(QString::fromUtf8("1 个历史会话")) &&
                box->detailedText().contains("old.swave") &&
                !box->detailedText().contains(QFileInfo(exporting).fileName());
            box->button(QMessageBox::Cancel)->click();
        });
        panel.clearSavedSessions();
        QVERIFY(onlyOldWasListed);
        QVERIFY(QFile::exists(exporting));
        QVERIFY(QFile::exists(active));
        QVERIFY(QFile::exists(old));
        QTRY_COMPARE(completed.count(), 1);
        QVERIFY(completed[0][0].toBool());
    }
    void rawLookupCountsClosedIntervalsAndHandlesDuplicateTimes()
    {
        SampleArchive archive(sampleChannelCount);
        const auto path = m_dir.filePath("raw-lookup.swave");
        QVERIFY(archive.create(path));
        const double times[] = {0, 0, 1, 2, 4};
        for (int i = 0; i < 5; ++i)
        {
            double values[] = {double(i), 2, 3, 4, 50, 1};
            QVERIFY(archive.append(times[i], values));
        }
        QCOMPARE(archive.countInRange(0, 0), 2);
        QCOMPARE(archive.countInRange(1, 2), 2);
        QCOMPARE(archive.countInRange(.1, .9), 0);
        QCOMPARE(archive.countInRange(4, 4), 1);
        QCOMPARE(archive.countInRange(0, 10), 5);
        QCOMPARE(archive.countInRange(-1, 1), -1);
        QCOMPARE(archive.countInRange(2, 1), -1);
        QCOMPARE(archive.countInRange(0, qQNaN()), -1);
        double time = -1;
        QVector<double> values;
        QVERIFY(archive.nearestSample(0, time, values));
        QCOMPARE(time, 0.0);
        QCOMPARE(values[0], 0.0);
        QVERIFY(archive.nearestSample(.5, time, values));
        QCOMPARE(time, 0.0); // 等距时选择更早时间
        QVERIFY(archive.nearestSample(1.6, time, values));
        QCOMPARE(time, 2.0);
        QCOMPARE(values[0], 3.0);
        QVERIFY(archive.nearestSample(100, time, values));
        QCOMPARE(time, 4.0);
        QVERIFY(!archive.nearestSample(-1, time, values));
        QVERIFY(!archive.nearestSample(qQNaN(), time, values));
        SampleArchive reader;
        QVERIFY(reader.open(path));
        QCOMPARE(reader.countInRange(0, 4), 5);
    }
    void measurementUsesRawSamplesAndAllIntervalStatistics()
    {
        const auto path = m_dir.filePath("raw-measurement.swave");
        SampleArchive archive(sampleChannelCount);
        QVERIFY(archive.create(path));
        qint64 validActuator = 0;
        for (int i = 0; i < 10000; ++i)
        {
            const bool valid = i % 100 <= 50;
            double values[] = {i * .01, 2, 1500, 1500, valid ? double(i % 100) : qQNaN(),
                               valid ? 2.0 : qQNaN()};
            QVERIFY(archive.append(i * .001, values));
            if (i >= 1234 && i <= 7654 && valid) ++validActuator;
        }
        QVERIFY(archive.flush());
        const auto cancel = std::make_shared<std::atomic_bool>(false);
        const auto view = readSessionView(path, 0, 10, cancel);
        bool found = false;
        for (const auto &point : view.points)
            found |= qAbs(point.time - 1.234) < 1e-9;
        QVERIFY(!found); // 该采样不是绘图抽稀后的保留点
        const auto measurement = readSessionMeasurement(path, 1.23405, true, 7.65404, cancel);
        QVERIFY(measurement.error.isEmpty());
        QVERIFY(measurement.hasA && measurement.hasB);
        QVERIFY(qAbs(measurement.a.time - 1.234) < 1e-9);
        QVERIFY(qAbs(measurement.a.values[0] - 12.34) < 1e-9);
        QVERIFY(qAbs(measurement.b.time - 7.654) < 1e-9);
        QVERIFY(qIsNaN(measurement.b.values[4]));
        QCOMPARE(measurement.count, 6421);
        QCOMPARE(measurement.stats[0].count, 6421);
        QVERIFY(qAbs(measurement.stats[0].mean - 44.44) < 1e-8);
        QCOMPARE(measurement.stats[4].count, validActuator);
        const auto reverse = readSessionMeasurement(path, 7.65404, true, 1.23405, cancel);
        QCOMPARE(reverse.count, measurement.count);
        QCOMPARE(reverse.stats[0].mean, measurement.stats[0].mean);
        QVERIFY(reverse.b.time < reverse.a.time);
        const auto one = readSessionMeasurement(path, 1.23405, false, 0, cancel);
        QVERIFY(one.hasA && !one.hasB);
        const auto bad = readSessionMeasurement(path, qQNaN(), true, 0, cancel);
        QVERIFY(!bad.error.isEmpty());
    }
    void rangeExportPreservesTimesMetadataAndExistingDestinations()
    {
        const auto path = m_dir.filePath("range-source.swave");
        SampleArchive archive(sampleChannelCount);
        QVERIFY(archive.create(path));
        for (int i = 0; i < 10; ++i)
        {
            double values[] = {double(i), 2, 3, 4, double(i * 10), 2};
            QVERIFY(archive.append(i, values));
        }
        QVERIFY(archive.flush());
        auto state = std::make_shared<ExportState>();
        state->total = archive.countInRange(2, 5);
        state->selectedRange = true; state->lower = 2; state->upper = 5;
        const auto json = m_dir.filePath("selected-range.json");
        QVERIFY(exportSession(path, json, state).ok);
        QFile file(json);
        QVERIFY(file.open(QIODevice::ReadOnly));
        const auto object = QJsonDocument::fromJson(file.readAll()).object();
        QCOMPARE(object["range_start_s"].toDouble(), 2.0);
        QCOMPARE(object["range_end_s"].toDouble(), 5.0);
        const auto samples = object["samples"].toArray();
        QCOMPARE(samples.size(), 4);
        QCOMPARE(samples[0].toObject()["time_s"].toDouble(), 2.0);
        QCOMPARE(samples[3].toObject()["time_s"].toDouble(), 5.0);
        QCOMPARE(samples[3].toObject()["actuator_position_pct"].toDouble(), 50.0);
        const auto csv = m_dir.filePath("selected-range.csv");
        QVERIFY(exportSession(path, csv, state).ok);
        QFile csvFile(csv);
        QVERIFY(csvFile.open(QIODevice::ReadOnly));
        const auto lines = csvFile.readAll().trimmed().split('\n');
        QCOMPARE(lines.size(), 5);
        QVERIFY(lines[1].startsWith("2,"));
        QVERIFY(lines[4].startsWith("5,"));
        csvFile.close();
        QVERIFY(csvFile.open(QIODevice::WriteOnly));
        csvFile.write("keep-existing"); csvFile.close();
        state->cancelled.store(true);
        QVERIFY(exportSession(path, csv, state).cancelled);
        QVERIFY(csvFile.open(QIODevice::ReadOnly));
        QCOMPARE(csvFile.readAll(), QByteArray("keep-existing"));
        csvFile.close();
        state->cancelled.store(false);
        state->lower = 5; state->upper = 2;
        QVERIFY(!exportSession(path, csv, state).ok);
        QVERIFY(csvFile.open(QIODevice::ReadOnly));
        QCOMPARE(csvFile.readAll(), QByteArray("keep-existing"));
        QVERIFY(!exportSession(path, path, state).ok);
    }
    void historyDownsamplingPreservesMissingActuatorFeedback()
    {
        const auto path = m_dir.filePath("missing-feedback-gap.swave");
        SampleArchive archive(sampleChannelCount);
        QVERIFY(archive.create(path));
        for (int i = 0; i < 10000; ++i)
        {
            const bool missing = i >= 1000 && i <= 8000;
            double values[] = {1, 2, 1500, 1500, missing ? qQNaN() : 50.0,
                               missing ? qQNaN() : 1.0};
            QVERIFY(archive.append(i * 1e-5, values));
        }
        QVERIFY(archive.flush());
        const auto view = readSessionView(path, 0, 1000, std::make_shared<std::atomic_bool>(false));
        bool hasGap = false;
        for (const auto &point : view.points)
            if (qIsNaN(point.values[4]) && qIsFinite(point.values[0])) hasGap = true;
        QVERIFY(hasGap);
        QVERIFY(view.points.size() < 100);
        QCOMPARE(view.count, 10000);
        QCOMPARE(view.stats[4].count, 2999);
    }
    void measurementControlsReadRawDataFreezeAndReset()
    {
        WavePanel panel;
        panel.resize(1200, 1000);
        panel.show();
        panel.startRecording();
        auto *mode = panel.findChild<QPushButton *>("measureModeButton");
        auto *exportButton = panel.findChild<QPushButton *>("exportSelectionButton");
        QVERIFY(!mode->isEnabled());
        QVERIFY(QMetaObject::invokeMethod(&panel, "togglePause", Q_ARG(bool, true)));
        panel.addData(0, {0, 2, 0, 1500, 50, 1});
        QVERIFY(mode->isEnabled()); // 空视图先冻结再收到数据，也能测量
        for (int i = 1; i <= 200; ++i)
            panel.addData(i * .1, {double(i), 2, double(i * 10), 1500, i % 2 ? qQNaN() : 50.0, 1});
        QVERIFY(panel.selectMeasurementPoint(5.12));
        QVERIFY(panel.selectMeasurementPoint(1.22)); // 上一轮查询未处理时继续选择 B
        QTRY_VERIFY(exportButton->isEnabled());
        QVERIFY(QMetaObject::invokeMethod(&panel, "onReplotTimeout"));
        for (auto *plot : panel.findChildren<QCustomPlot *>())
        {
            int marks = 0;
            for (int i = 0; i < plot->itemCount(); ++i)
                if (auto *label = dynamic_cast<QCPItemText *>(plot->item(i)))
                    if (label->text() == "A" || label->text() == "B")
                    {
                        QVERIFY(label->visible());
                        QVERIFY(qAbs(label->position->coords().x() -
                            (label->text() == "A" ? 5.1 : 1.2)) < 1e-9);
                        ++marks;
                    }
            QCOMPARE(marks, 2);
        }
        const auto info = panel.findChild<QLabel *>("measurementInfo")->text();
        QVERIFY(info.contains("5.100000"));
        QVERIFY(info.contains("1.200000"));
        QVERIFY(info.contains("-3.900000"));
        panel.showMeasurementDetails();
        auto *table = panel.findChild<QTableWidget *>("measurementTable");
        QVERIFY(table);
        QCOMPARE(table->item(0, 1)->text(), QString("51.000"));
        QCOMPARE(table->item(0, 2)->text(), QString("12.000"));
        QCOMPARE(table->item(0, 3)->text(), QString("-39.000"));
        QCOMPARE(table->item(0, 8)->text(), QString("40"));
        QCOMPARE(table->item(4, 1)->text(), QString("--"));
        QCOMPARE(table->item(4, 8)->text(), QString("20"));
        QVERIFY(!panel.selectMeasurementPoint(1000));
        QVERIFY(exportButton->isEnabled());
        panel.addData(20.1, {201, 2, 2010, 1500, 51, 2});
        QCOMPARE(panel.sampleCount(), 202); // 冻结测量不停止记录
        QSignalSpy exported(&panel, &WavePanel::exportFinished);
        const auto output = m_dir.filePath("gui-selected.csv");
        QVERIFY(panel.exportRangeTo(output, 2, 3));
        QTRY_COMPARE(exported.count(), 1);
        QVERIFY(exported[0][0].toBool());
        QFile file(output);
        QVERIFY(file.open(QIODevice::ReadOnly));
        QCOMPARE(file.readAll().trimmed().split('\n').size(), 12);
        QVERIFY(!panel.exportRangeTo(m_dir.filePath("empty.csv"), 1000, 2000));
        QVERIFY(!QFile::exists(m_dir.filePath("empty.csv")));
        panel.clearMeasurement();
        QVERIFY(!exportButton->isEnabled());
        panel.showWholeSession();
        auto *quality = panel.findChild<QCustomPlot *>("qualityPlot");
        auto *actuator = panel.findChild<QCustomPlot *>("actuatorPlot");
        QTRY_VERIFY(quality->graph(0)->dataCount() > 0);
        QTest::qWait(50);
        QTest::mouseClick(quality, Qt::LeftButton, Qt::NoModifier,
            QPoint(qRound(quality->xAxis->coordToPixel(2.5)), quality->axisRect()->rect().center().y()));
        QTRY_VERIFY(panel.findChild<QPushButton *>("measurementDetailsButton")->isEnabled());
        QTest::mouseClick(actuator, Qt::LeftButton, Qt::NoModifier,
            QPoint(qRound(actuator->xAxis->coordToPixel(9.3)), actuator->axisRect()->rect().center().y()));
        QTRY_VERIFY(exportButton->isEnabled());
        const auto screenshot = qEnvironmentVariable("SERIAL_WAVE_SCREENSHOT");
        if (!screenshot.isEmpty())
        {
            panel.showMeasurementDetails();
            QVERIFY(table->window()->grab().save(screenshot + ".measure-details.png"));
            table->window()->hide();
            QVERIFY(QMetaObject::invokeMethod(&panel, "onReplotTimeout"));
            QTest::qWait(50);
            QVERIFY(panel.grab().save(screenshot + ".measure.png"));
        }
        QVERIFY(panel.selectMeasurementPoint(10));
        panel.clearData(); // 未完成读取不能把上一会话的测量结果写回新会话
        QVERIFY(!mode->isChecked());
        QTest::qWait(80);
        QVERIFY(!exportButton->isEnabled());
        QVERIFY(!panel.findChild<QLabel *>("measurementInfo")->isVisible());
        QVERIFY(quality->interactions().testFlag(QCP::iRangeDrag));
    }
    void wholeSessionAndTimeJumpKeepThreePlotsSynchronized()
    {
        WavePanel panel;
        panel.startRecording();
        for (int i = 0; i <= 200; ++i) panel.addData(i * .5, {1, 2, 3, 4, 50, 1});
        panel.showWholeSession();
        auto *quality = panel.findChild<QCustomPlot *>("qualityPlot");
        QCOMPARE(quality->xAxis->range().lower, 0.0);
        QCOMPARE(quality->xAxis->range().upper, 100.0);
        panel.jumpToTime(40);
        QCOMPARE(quality->xAxis->range().lower, 35.0);
        QCOMPARE(quality->xAxis->range().upper, 45.0);
        panel.jumpToTime(-1);
        panel.jumpToTime(1000);
        QCOMPARE(quality->xAxis->range().lower, 35.0);
        panel.findChild<QDoubleSpinBox *>("jumpTimeInput")->setValue(60);
        panel.findChild<QPushButton *>("jumpTimeButton")->click();
        for (auto *plot : panel.findChildren<QCustomPlot *>())
        {
            QCOMPARE(plot->xAxis->range().lower, 55.0);
            QCOMPARE(plot->xAxis->range().upper, 65.0);
        }
        QCOMPARE(panel.sampleCount(), 201);
        QVERIFY(panel.isRecording());
        panel.jumpToTime(0);
        QCOMPARE(quality->xAxis->range().lower, 0.0);
    }
    void frozenViewIncludesSamplesAppendedWhileReadWasFinishing()
    {
        WavePanel panel;
        panel.startRecording();
        panel.addData(0, {1, 2, 3, 4, 50, 1});
        panel.addData(.1, {1, 2, 3, 4, 50, 1});
        auto *plot = panel.findChild<QCustomPlot *>("qualityPlot");
        plot->xAxis->setRange(0, 5); // 排队一次冻结视图读取
        QVERIFY(QMetaObject::invokeMethod(&panel, "loadView"));
        QTest::qSleep(100); // 工作线程完成，暂不派发 GUI finished 槽
        panel.addData(.2, {9, 2, 3, 4, 60, 2});
        QTRY_VERIFY(plot->graph(0)->dataCount() == 3);
        QCOMPARE((plot->graph(0)->data()->constEnd() - 1)->key, .2);
        QCOMPARE((plot->graph(0)->data()->constEnd() - 1)->value, 9.0);
    }
    void cleanupProtectsCancelledMeasurementUntilItsResultIsHandled()
    {
        const auto directory = m_dir.filePath("cleanup-measurement");
        QVERIFY(QDir().mkpath(directory));
        const auto previous = QSettings().value("recording/directory");
        QSettings().setValue("recording/directory", directory);
        auto restore = qScopeGuard([&] { QSettings().setValue("recording/directory", previous); });
        const auto old = createTestSession(directory, "old");
        WavePanel panel;
        panel.startRecording();
        panel.addData(0, {1, 2, 3, 4, 50, 1});
        const auto measuring = panel.bufferFileName();
        QVERIFY(panel.selectMeasurementPoint(0));
        panel.clearData();
        bool protectedWhileFinishing = false;
        QTimer::singleShot(0, &panel, [&]
        {
            auto *box = qobject_cast<QMessageBox *>(QApplication::activeModalWidget());
            if (!box) return;
            protectedWhileFinishing = box->text().contains(QString::fromUtf8("1 个历史会话")) &&
                box->detailedText().contains("old.swave") &&
                !box->detailedText().contains(QFileInfo(measuring).fileName());
            box->button(QMessageBox::Cancel)->click();
        });
        panel.clearSavedSessions();
        QVERIFY(protectedWhileFinishing);
        QVERIFY(QFile::exists(measuring));
        QVERIFY(QFile::exists(old));
    }
    void comparisonPlotsAndRender()
    {
        MainWindow w;
        w.show();
        w.resize(1700, 1300);
        w.resetLayout();
        auto *wave = w.findChild<WavePanel *>();
        wave->startRecording();
        for (int i = 0; i < 400; ++i)
            wave->addData(i * .05, {10 + 2 * std::sin(i * .1), 2 + .5 * std::cos(i * .08),
                                    1450 + 30 * std::sin(i * .07), 1500,
                                    50 + 40 * std::sin(i * .015), double(ActuatorState::Extending)});
        MachineStatus status;
        status.crushRate = 11.6;
        status.crushRateAvg = 10.1;
        status.impurityRate = 2.4;
        status.impurityRateAvg = 2;
        status.rpm = 1450;
        status.rpmTarget = 1500;
        status.actuatorPosition = 50 + 40 * std::sin(399 * .015);
        status.actuatorState = ActuatorState::Extending;
        status.running = true;
        status.frames = 400;
        status.updateHz = 20;
        auto *statusPanel = w.findChild<StatusPanel *>();
        statusPanel->setConnected(true);
        statusPanel->updateStatus(status);
        QMetaObject::invokeMethod(w.findChild<RecordingPanel *>(), "refreshStats");
        QTest::qWait(150);
        const auto plots = wave->findChildren<QCustomPlot *>();
        QCOMPARE(plots.size(), 3);
        QVERIFY(plots[0]->graph(0)->dataCount() > 0);
        QCOMPARE(wave->findChild<QCustomPlot *>("speedPlot")->graph(1)->data()->constBegin()->value,
                 1500.);
        QCOMPARE(plots[0]->xAxis->range().upper, plots[1]->xAxis->range().upper);
        auto *speed = wave->findChild<QCustomPlot *>("speedPlot");
        auto *target = speed->graph(1);
        auto *legendItem = speed->legend->itemWithPlottable(target);
        QVERIFY(legendItem);
        speed->replot();
        QVERIFY(speed->rect().contains(legendItem->outerRect().center()));
        const auto recorded = wave->sampleCount();
        const bool targetVisible = target->visible();
        QTest::mouseClick(speed, Qt::LeftButton, Qt::NoModifier, legendItem->outerRect().center());
        QCOMPARE(target->visible(), !targetVisible);
        QTest::mouseClick(speed, Qt::LeftButton, Qt::NoModifier, legendItem->outerRect().center());
        QCOMPARE(target->visible(), targetVisible);
        QCOMPARE(wave->sampleCount(), recorded);
        const auto output = qEnvironmentVariable("SERIAL_WAVE_SCREENSHOT");
        if (!output.isEmpty())
            QVERIFY(w.grab().save(output));
        w.close();
    }
};
QTEST_MAIN(SerialWaveTests)
#include "test_serial_wave.moc"
