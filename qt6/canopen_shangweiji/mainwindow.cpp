#include "mainwindow.h"
#include "canpanel.h"
#include "canopen/canopenconsole.h"
#include "configstatuspanel.h"
#include "wavepanel.h"
#include "logpanel.h"
#include "uartterminal.h"
#include "serialpanel.h"
#include "shellcommanddialog.h"
#include "commandbar.h"
#include "recordingpanel.h"
#include "statuspanel.h"
#include "project/projectcontext.h"
#include <QBoxLayout>
#include <QFileDialog>
#include <QCoreApplication>
#include <QDockWidget>
#include <QMenuBar>
#include <QStatusBar>
#include <QSettings>
#include <QCloseEvent>
#include <QMessageBox>
#include <QFileInfo>
#include <memory>
#include <QTimer>
#include <QSplitter>
#include <QScreen>
#include <QAction>
#include <QToolBar>
#include <QLineEdit>
#include <QComboBox>
#include <QDoubleSpinBox>
#include <QFrame>
#include <QFormLayout>
#include <QGridLayout>
#include <QLabel>
#include <QPushButton>
#include <QScrollArea>
#include <QSpinBox>
#include <QShowEvent>
#include <QDialog>
#include <QDialogButtonBox>
#include <QTextBrowser>
#include <QStackedWidget>
#include <QTabBar>
#include <initializer_list>
#include <utility>

namespace
{
constexpr int kLayoutVersion = 4;
constexpr int kConsoleWidth = 520;
constexpr int kWindowHeightRevision = 1;

QSize defaultWindowSize(QScreen *screen)
{
    QSize size(1700, 1300);
    if (screen)
    {
        const auto available = screen->availableGeometry();
        size.setWidth(qMin(size.width(), available.width()));
        size.setHeight(qMin(size.height(), qMax(1, available.height() - 40)));
    }
    return size;
}
} // namespace

MainWindow::MainWindow(QWidget *parent)
    : QMainWindow(parent)
{
    setWindowTitle(tr("迹波 · 设备数据采集与波形分析"));
    resize(defaultWindowSize(QGuiApplication::primaryScreen()));
    auto *central = new QWidget(this);
    auto *layout = new QVBoxLayout(central);
    layout->setContentsMargins(8, 8, 8, 8);
    layout->setSpacing(8);
    auto *config = new ConfigStatusPanel(central);
    auto *canBus = config->canPanel();
    auto *consoleUart = config->consoleSerialPanel();
    m_statusPanel = config->statusPanel();
    m_recordingPanel = config->recordingPanel();
    m_wavePanel = new WavePanel(central);
    m_recordingPanel->setWavePanel(m_wavePanel);
    layout->addWidget(config);
    layout->addWidget(m_wavePanel, 1);
    setCentralWidget(central);
    m_logDock = new QDockWidget(tr("控制台与日志"), this);
    m_logDock->setObjectName("consoleDock");
    m_logDock->setAllowedAreas(Qt::BottomDockWidgetArea | Qt::RightDockWidgetArea);
    auto *console = new QWidget(m_logDock);
    auto *consoleLayout = new QVBoxLayout(console);
    consoleLayout->setContentsMargins(10, 8, 10, 10);
    consoleLayout->setSpacing(8);
    auto *tabs = new QTabBar(console);
    tabs->setObjectName("consoleTabs");
    tabs->setDocumentMode(true);
    tabs->setDrawBase(false);
    tabs->setExpanding(true);
    tabs->setUsesScrollButtons(false);
    tabs->setAccessibleName(tr("控制台模式"));
    const int uartTab = tabs->addTab(tr("UART"));
    const int terminalTab = tabs->addTab(tr("UART 终端"));
    const int canopenTab = tabs->addTab(tr("CANopen"));
    const int quickTab = tabs->addTab(tr("快速设置"));
    consoleLayout->addWidget(tabs);

    auto *consolePages = new QStackedWidget(console);
    auto *commandPage = new QWidget(consolePages);
    commandPage->setObjectName("consoleCommandPage");
    auto *commandLayout = new QVBoxLayout(commandPage);
    commandLayout->setContentsMargins(0, 0, 0, 0);
    commandLayout->setSpacing(10);
    m_commandBar = new CommandBar(commandPage);
    const auto queueConsoleUart = [this, consoleUart](const QByteArray &payload)
    {
        const qint64 written = consoleUart->sendData(payload);
        if (written == payload.size())
            return true;
        LogPanel::warning(tr("UART 发送未完整排队：%1/%2 字节")
                              .arg(qMax(qint64(0), written)).arg(payload.size()));
        return false;
    };
    auto *shellCommands = new ShellCommandDialog(this);
    shellCommands->setConnected(consoleUart->isOpen());
    connect(consoleUart, &SerialPanel::connectionChanged, shellCommands, &ShellCommandDialog::setConnected);
    connect(consoleUart, &SerialPanel::dataReceived, shellCommands, &ShellCommandDialog::receive);
    connect(shellCommands, &ShellCommandDialog::queryRequested, this, [this, shellCommands, queueConsoleUart]
    {
        if (queueConsoleUart(QByteArrayLiteral("shell-info\r")))
            logConsoleTransmission(tr("已排队 [UART] shell-info"));
        else
            shellCommands->sendFailed();
    });
    auto *getShellCommands = new QPushButton(tr("获取命令列表…"), commandPage);
    getShellCommands->setObjectName("getShellCommands");
    getShellCommands->setToolTip(tr("通过控制台 UART 向下位机读取 shell-info"));
    getShellCommands->setProperty("compactAction", true);
    connect(getShellCommands, &QPushButton::clicked, shellCommands, [shellCommands]
    {
        shellCommands->show();
        shellCommands->raise();
        shellCommands->activateWindow();
        shellCommands->query();
    });
    connect(consoleUart, &SerialPanel::connectionChanged, tabs, [this, tabs, uartTab, terminalTab](bool connected)
    {
        m_commandBar->setConnected(connected);
        tabs->setTabText(uartTab, connected ? tr("UART · 在线") : tr("UART"));
        tabs->setTabToolTip(terminalTab, connected ? tr("UART 已连接") : tr("请先连接控制台 UART"));
    });

    auto *quickSettings = new QWidget(commandPage);
    quickSettings->setObjectName("quickSettingsPage");
    auto *quickLayout = new QVBoxLayout(quickSettings);
    quickLayout->setContentsMargins(0, 0, 0, 0);
    quickLayout->setSpacing(8);
    quickSettings->setStyleSheet(QStringLiteral(R"(
        QFrame[parameterCard="true"] {
            background: #252629;
            border: 1px solid #383b41;
            border-radius: 8px;
        }
        QLabel[parameterTitle="true"] { color: #e4e9f2; font-weight: bold; }
        QLabel[parameterUnit="true"] { color: #9da6b5; }
        QAbstractSpinBox, QComboBox, QLineEdit { min-height: 22px; }
        QAbstractSpinBox:focus, QComboBox:focus { border-color: #528df5; }
        QPushButton[parameterApply="true"]:enabled {
            background: #235fbe; border-color: #3875d2; color: white;
        }
        QPushButton[parameterApply="true"]:hover { background: #2d6cd0; }
    )"));
    auto *header = new QHBoxLayout;
    auto *quickHint = new QLabel(quickSettings);
    quickHint->setWordWrap(true);
    header->addWidget(quickHint, 1);
    auto *quickLogToggle = new QPushButton(tr("显示日志"), quickSettings);
    quickLogToggle->setObjectName("quickLogToggle");
    quickLogToggle->setCheckable(true);
    header->addWidget(quickLogToggle);
    quickLayout->addLayout(header);

    auto *quickScroll = new QScrollArea(quickSettings);
    quickScroll->setFrameShape(QFrame::NoFrame);
    quickScroll->setWidgetResizable(true);
    quickScroll->setHorizontalScrollBarPolicy(Qt::ScrollBarAlwaysOff);
    quickScroll->setMinimumHeight(152);
    auto *quickContent = new QWidget;
    quickScroll->setWidget(quickContent);
    quickLayout->addWidget(quickScroll, 1);
    auto *cards = new QVBoxLayout(quickContent);
    cards->setContentsMargins(0, 0, 4, 0);
    cards->setSpacing(8);
    const auto addCard = [cards, quickContent](const QString &title)
    {
        auto *card = new QFrame(quickContent);
        card->setProperty("parameterCard", true);
        auto *body = new QVBoxLayout(card);
        body->setContentsMargins(12, 10, 12, 10);
        body->setSpacing(8);
        auto *heading = new QLabel(title, card);
        heading->setProperty("parameterTitle", true);
        body->addWidget(heading);
        cards->addWidget(card);
        return body;
    };

    const auto makeReplyLabel = [quickContent](const char *name)
    {
        auto *label = new QLabel(quickContent);
        label->setObjectName(name);
        label->setTextFormat(Qt::PlainText);
        label->setWordWrap(true);
        label->hide();
        return label;
    };
    auto *speedReply = makeReplyLabel("quickSpeedReply");
    auto *pwmReply = makeReplyLabel("quickPwmReply");
    auto *pidReply = makeReplyLabel("quickPidReply");
    auto *actuatorReply = makeReplyLabel("quickActuatorReply");
    auto *autoModeReply = makeReplyLabel("quickAutoModeReply");

    auto *fields = new QGridLayout;
    fields->setColumnStretch(1, 1);
    addCard(tr("电机运行"))->addLayout(fields);
    auto *speedLabel = new QLabel(tr("目标转速"), quickSettings);
    auto *speed = new QDoubleSpinBox(quickSettings);
    speed->setObjectName("quickTargetRpm");
    speed->setRange(-250, 250);
    speed->setDecimals(2);
    speed->setSuffix(tr(" rpm"));
    speed->setToolTip(tr("设置 PID 目标转速。0 为停机滑行。"));
    speedLabel->setBuddy(speed);
    auto *setSpeed = new QPushButton(tr("设置"), quickSettings);
    setSpeed->setObjectName("quickSetSpeed");
    auto *readSpeed = new QPushButton(tr("读取状态"), quickSettings);
    readSpeed->setObjectName("quickReadSpeed");
    fields->addWidget(speedLabel, 0, 0);
    fields->addWidget(speed, 0, 1);
    fields->addWidget(setSpeed, 0, 2);
    fields->addWidget(readSpeed, 0, 3);
    fields->addWidget(speedReply, 1, 1, 1, 3);

    auto *pwmLabel = new QLabel(tr("手动 PWM"), quickSettings);
    auto *pwm = new QSpinBox(quickSettings);
    pwm->setObjectName("quickManualPwm");
    pwm->setRange(-1000, 1000);
    pwm->setToolTip(tr("应用后切到手动模式。0 为停机滑行。"));
    pwmLabel->setBuddy(pwm);
    auto *setPwm = new QPushButton(tr("设置"), quickSettings);
    setPwm->setObjectName("quickSetPwm");
    fields->addWidget(pwmLabel, 2, 0);
    fields->addWidget(pwm, 2, 1);
    fields->addWidget(setPwm, 2, 2);
    fields->addWidget(pwmReply, 3, 1, 1, 3);

    auto *pidLabel = new QLabel(tr("PID 调速"), quickSettings);
    auto *pid = new QComboBox(quickSettings);
    pid->setObjectName("quickPidMode");
    pid->addItem(tr("关闭并滑行"), QByteArrayLiteral("off"));
    pid->addItem(tr("开启，按已设转速运行"), QByteArrayLiteral("on"));
    pidLabel->setBuddy(pid);
    auto *setPid = new QPushButton(tr("设置"), quickSettings);
    setPid->setObjectName("quickSetPid");
    auto *readPid = new QPushButton(tr("读取状态"), quickSettings);
    readPid->setObjectName("quickReadPid");
    fields->addWidget(pidLabel, 4, 0);
    fields->addWidget(pid, 4, 1);
    fields->addWidget(setPid, 4, 2);
    fields->addWidget(readPid, 4, 3);
    fields->addWidget(pidReply, 5, 1, 1, 3);
    for (auto *button : {setSpeed, setPwm, setPid})
        button->setProperty("parameterApply", true);
    for (auto *button : {readSpeed, readPid})
        button->setText(tr("读取"));

    auto *actuatorRow = new QHBoxLayout;
    auto *actuatorLabel = new QLabel(tr("目标行程"), quickContent);
    auto *actuatorPosition = new QDoubleSpinBox(quickContent);
    actuatorPosition->setObjectName("quickActuatorPosition");
    actuatorPosition->setRange(0, actuatorStrokeMm);
    actuatorPosition->setDecimals(2);
    actuatorPosition->setSuffix(tr(" mm"));
    actuatorPosition->setToolTip(tr("移动到指定位置。下位机需先建立当前位置参考。"));
    actuatorLabel->setBuddy(actuatorPosition);
    auto *setActuator = new QPushButton(tr("设置"), quickContent);
    setActuator->setObjectName("quickSetActuatorPosition");
    setActuator->setProperty("parameterApply", true);
    actuatorRow->addWidget(actuatorLabel);
    actuatorRow->addWidget(actuatorPosition, 1);
    actuatorRow->addWidget(setActuator);
    auto *actuatorCard = addCard(tr("推杆行程"));
    actuatorCard->addLayout(actuatorRow);
    actuatorCard->addWidget(actuatorReply);

    auto *autoMode = new QPushButton(tr("读取状态"), quickContent);
    autoMode->setObjectName("quickAutoMode");
    autoMode->setCheckable(true);
    autoMode->setToolTip(tr("亮起表示设备确认已开启，熄灭表示已关闭。"));
    auto *autoModeCard = addCard(tr("自动模式"));
    autoModeCard->addWidget(autoMode);
    autoModeCard->addWidget(autoModeReply);

    auto *pendingNote = new QLabel(tr("待接入参数 · 固件支持在线读写后可用"), quickContent);
    pendingNote->setObjectName("hintText");
    pendingNote->setWordWrap(true);
    cards->addWidget(pendingNote);
    const auto addPendingCard = [addCard, quickContent](
        const QString &title, std::initializer_list<std::pair<QString, QString>> parameters)
    {
        auto *parametersGrid = new QGridLayout;
        parametersGrid->setColumnStretch(1, 1);
        int row = 0;
        for (const auto &[name, unit] : parameters)
        {
            auto *label = new QLabel(name, quickContent);
            auto *value = new QLineEdit(quickContent);
            value->setPlaceholderText(QStringLiteral("—"));
            value->setEnabled(false);
            label->setBuddy(value);
            auto *unitLabel = new QLabel(unit, quickContent);
            unitLabel->setProperty("parameterUnit", true);
            auto *set = new QPushButton(QObject::tr("设置"), quickContent);
            set->setProperty("pendingParameter", true);
            set->setEnabled(false);
            parametersGrid->addWidget(label, row, 0);
            parametersGrid->addWidget(value, row, 1);
            parametersGrid->addWidget(unitLabel, row, 2);
            parametersGrid->addWidget(set, row, 3);
            ++row;
        }
        addCard(title)->addLayout(parametersGrid);
    };
    addPendingCard(tr("速度规划"), {{tr("加速度"), tr("rpm/s")},
                                   {tr("减速度"), tr("rpm/s")},
                                   {tr("加加速度"), tr("rpm/s²")}});
    addPendingCard(tr("电流环"), {{QStringLiteral("Kp"), {}}, {QStringLiteral("Ki"), {}}});
    addPendingCard(tr("速度环"), {{QStringLiteral("Kp"), {}}, {QStringLiteral("Ki"), {}},
                                 {tr("速度前馈"), {}}, {tr("加速度前馈"), {}}, {tr("滤波等级"), {}}});
    addPendingCard(tr("位置环"), {{QStringLiteral("Kp"), {}}, {QStringLiteral("Ki"), {}},
                                 {QStringLiteral("Kd"), {}}});
    cards->addStretch();

    struct QuickReply
    {
        QLabel *label = nullptr;
        QByteArray prefix;
        QByteArray buffer;
    };
    const auto reply = std::make_shared<QuickReply>();
    auto *replyTimer = new QTimer(quickSettings);
    replyTimer->setSingleShot(true);
    const auto setQuickButtons =
        [setSpeed, readSpeed, setPwm, setPid, readPid, setActuator, autoMode](bool enabled)
    {
        for (auto *button : {setSpeed, readSpeed, setPwm, setPid, readPid, setActuator, autoMode})
            button->setEnabled(enabled);
    };
    const auto resetAutoMode = [autoMode]
    {
        autoMode->setProperty("stateKnown", false);
        autoMode->setChecked(false);
        autoMode->setText(tr("读取状态"));
    };
    const auto updateQuickConnection = [=](bool connected)
    {
        setQuickButtons(connected);
        replyTimer->stop();
        *reply = {};
        resetAutoMode();
        for (auto *label : {speedReply, pwmReply, pidReply, actuatorReply, autoModeReply})
            label->hide();
        quickHint->setText(connected ? tr("控制台 UART 已连接")
                                     : tr("请先连接控制台 UART"));
    };
    updateQuickConnection(consoleUart->isOpen());
    connect(consoleUart, &SerialPanel::connectionChanged, quickSettings, updateQuickConnection);
    const auto sendQuickCommand = [this, queueConsoleUart, reply, replyTimer, setQuickButtons](
        const QByteArray &command, const QByteArray &prefix, QLabel *label)
    {
        if (reply->label)
            return;
        if (queueConsoleUart(command + '\r'))
        {
            reply->label = label;
            reply->prefix = prefix;
            setQuickButtons(false);
            replyTimer->start(1500);
            label->setText(tr("已排队 · 等待设备回复"));
            logConsoleTransmission(tr("已排队 [UART] ") + QString::fromLatin1(command));
        }
        else
            label->setText(tr("UART 发送未完整排队"));
        label->show();
    };
    connect(setSpeed, &QPushButton::clicked, quickSettings, [speed, speedReply, sendQuickCommand]
    {
        sendQuickCommand("speed " + QByteArray::number(speed->value(), 'f', 2), "target_rpm=", speedReply);
    });
    connect(readSpeed, &QPushButton::clicked, quickSettings,
            [sendQuickCommand, speedReply] { sendQuickCommand("speed", "target_rpm=", speedReply); });
    connect(setPwm, &QPushButton::clicked, quickSettings, [pwm, pwmReply, sendQuickCommand]
    {
        sendQuickCommand("pwm " + QByteArray::number(pwm->value()), "manual_pwm=", pwmReply);
    });
    connect(setPid, &QPushButton::clicked, quickSettings, [pid, pidReply, sendQuickCommand]
    {
        sendQuickCommand("pid " + pid->currentData().toByteArray(), "pid=", pidReply);
    });
    connect(readPid, &QPushButton::clicked, quickSettings,
            [sendQuickCommand, pidReply] { sendQuickCommand("pid", "pid=", pidReply); });
    connect(setActuator, &QPushButton::clicked, quickSettings, [actuatorPosition, actuatorReply, sendQuickCommand]
    {
        sendQuickCommand("actuator goto " + QByteArray::number(actuatorPosition->value(), 'f', 2),
                         "actuator command accepted", actuatorReply);
    });
    const auto requestAutoMode = [autoModeReply, sendQuickCommand](const QByteArray &command)
    {
        sendQuickCommand(command, "automode=", autoModeReply);
    };
    connect(autoMode, &QPushButton::clicked, quickSettings, [autoMode, requestAutoMode](bool checked)
    {
        const bool known = autoMode->property("stateKnown").toBool();
        autoMode->setChecked(known && !checked);
        requestAutoMode(!known ? "automode" : checked ? "automode on" : "automode off");
    });
    connect(replyTimer, &QTimer::timeout, quickSettings, [=]
    {
        if (reply->label == autoModeReply)
            resetAutoMode();
        reply->label->setText(tr("等待设备回执超时"));
        reply->label = nullptr;
        setQuickButtons(consoleUart->isOpen());
    });
    connect(consoleUart, &SerialPanel::dataReceived, quickSettings, [=](const QByteArray &bytes)
    {
        auto &buffer = reply->buffer;
        const auto previousSize = buffer.size();
        buffer.append(bytes);
        qsizetype start = 0;
        for (qsizetype i = previousSize; i < buffer.size(); ++i)
        {
            if (buffer[i] != '\r' && buffer[i] != '\n')
                continue;
            const auto line = buffer.mid(start, i - start).trimmed();
            start = i + 1;
            if (line == "automode=on" || line == "automode=off")
            {
                const bool on = line == "automode=on";
                autoMode->setProperty("stateKnown", true);
                autoMode->setChecked(on);
                autoMode->setText(on ? tr("已开启") : tr("已关闭"));
            }
            if (!reply->label)
                continue;
            const bool rejected = line == "unknown command" || line == "invalid arguments" ||
                                  line == "reply too long" || line == "actuator busy" ||
                                  line.startsWith("automode active,");
            if (!rejected && !line.startsWith(reply->prefix))
                continue;
            reply->label->setText((rejected ? tr("设备拒绝 · %1") : tr("设备已接受 · %1"))
                                      .arg(QString::fromUtf8(line.left(256))));
            reply->label = nullptr;
            replyTimer->stop();
            setQuickButtons(consoleUart->isOpen());
        }
        buffer.remove(0, start);
        if (buffer.size() > 4096)
            buffer.clear();
    });
    m_logPanel = new LogPanel(commandPage);
    LogPanel::setInstance(m_logPanel);
    connect(quickLogToggle, &QPushButton::toggled, m_logPanel, [this, quickLogToggle](bool visible)
    {
        quickLogToggle->setText(visible ? tr("隐藏日志") : tr("显示日志"));
        m_logPanel->setVisible(visible);
    });
    commandLayout->addWidget(m_commandBar);
    commandLayout->addWidget(getShellCommands, 0, Qt::AlignRight);
    commandLayout->addWidget(quickSettings, 1);
    quickSettings->hide();
    commandLayout->addWidget(m_logPanel, 2);
    consolePages->addWidget(commandPage);
    auto *terminal = new UartTerminal(consolePages);
    consolePages->addWidget(terminal);
    // 工程上下文：信号表 + 图表 + 状态卡 + 快捷指令的定义与实时值都归它，
    // 各面板订阅同一份，改一次定义所有面板同步。
    m_project = new ProjectContext(this);
    connect(m_project, &ProjectContext::projectPathChanged, this, &MainWindow::updateProjectTitle);
    connect(m_project, &ProjectContext::dirtyChanged, this, [this](bool) { updateProjectTitle(); });
    updateProjectTitle();
    auto *canopen = new CanopenConsole(canBus, m_wavePanel, m_project, consolePages);
    consolePages->addWidget(canopen);
    connect(canopen, &CanopenConsole::connectionChanged, tabs, [tabs, canopenTab](bool connected)
    {
        tabs->setTabText(canopenTab, connected ? tr("CANopen · 在线") : tr("CANopen"));
    });
    connect(canopen, &CanopenConsole::connectionChanged, m_statusPanel, [this](bool connected)
    {
        m_statusPanel->setConnected(connected);
        m_statusPanel->setReplayMode(m_wavePanel->isPlayback());
    });
    connect(canopen, &CanopenConsole::sampleReceived, m_statusPanel, &StatusPanel::updateTelemetry);
    connect(canopen, &CanopenConsole::sampleSourcesReset, m_statusPanel, &StatusPanel::reset);
    connect(tabs, &QTabBar::currentChanged, consolePages, [=](int tab)
    {
        if (tab == terminalTab)
        {
            consolePages->setCurrentWidget(terminal);
            terminal->focusTerminal();
        }
        else if (tab == canopenTab)
            consolePages->setCurrentWidget(canopen);
        else
        {
            const bool quick = tab == quickTab;
            m_commandBar->setVisible(!quick);
            quickSettings->setVisible(quick);
            m_logPanel->setVisible(!quick || quickLogToggle->isChecked());
            consolePages->setCurrentWidget(commandPage);
            if (quick && autoMode->isEnabled() && !autoMode->property("stateKnown").toBool())
                requestAutoMode("automode");
        }
    });

    connect(consoleUart, &SerialPanel::dataReceived, terminal, &UartTerminal::receive);
    connect(consoleUart, &SerialPanel::connectionChanged, terminal, &UartTerminal::setConnected);
    connect(terminal, &UartTerminal::inputReady, terminal, [terminal, consoleUart](const QByteArray &bytes)
    {
        const auto written = consoleUart->sendData(bytes);
        if (written != bytes.size())
            terminal->showWriteError(tr("UART 发送未完整排队：%1/%2 字节")
                                         .arg(qMax(qint64(0), written)).arg(bytes.size()));
    });
    consoleLayout->addWidget(consolePages, 1);
    m_logDock->setWidget(console);
    m_logDock->setMinimumWidth(380);
    addDockWidget(Qt::RightDockWidgetArea, m_logDock);
    sizeConsoleDock();
    // 「工程」放最左边：信号表/图表/状态卡/快捷指令都从这里换。
    // 快捷键避开文件菜单已占用的 Ctrl+N 和 Ctrl+O。
    auto *project = menuBar()->addMenu(tr("工程"));
    project->addAction(tr("新建工程"), this, &MainWindow::newProject);
    auto *openProject = project->addAction(tr("打开工程…"), this, &MainWindow::openProject);
    openProject->setShortcut(QKeySequence(QStringLiteral("Ctrl+Shift+O")));
    project->addAction(tr("保存工程"), this, &MainWindow::saveProject);
    project->addAction(tr("工程另存为…"), this, &MainWindow::saveProjectAs);
    auto *file = menuBar()->addMenu(tr("文件"));
    auto *newSession = file->addAction(tr("新建采集会话"), m_wavePanel, &WavePanel::clearData);
    newSession->setShortcut(QKeySequence::New);
    auto *open = file->addAction(tr("打开会话…"), m_wavePanel, &WavePanel::openSessionDialog);
    open->setShortcut(QKeySequence::Open);
    file->addAction(tr("导出当前会话…"), m_wavePanel, &WavePanel::exportDataDialog);
    file->addAction(tr("会话另存为…"), m_wavePanel, &WavePanel::saveSessionAsDialog);
    file->addSeparator();
    file->addAction(tr("选择记录保存目录…"), m_wavePanel, &WavePanel::chooseRecordingDirectory);
    file->addAction(tr("打开记录目录"), m_wavePanel, &WavePanel::showRecordingDirectory);
    file->addAction(tr("清理历史会话…"), m_wavePanel, &WavePanel::clearSavedSessions);
    file->addSeparator();
    file->addAction(tr("退出"), this, &QWidget::close);
    auto *view = menuBar()->addMenu(tr("视图"));
    auto *canopenDiagnostics = view->addAction(tr("CANopen 诊断…"), this, [this, tabs, canopenTab]
    {
        m_logDock->show();
        m_logDock->raise();
        tabs->setCurrentIndex(canopenTab);
    });
    canopenDiagnostics->setObjectName("canopenDiagnosticsAction");
    // 入口属于主窗口，控制台关闭后菜单、工具栏和快捷键仍可使用。
    m_consoleAction = new QAction(tr("控制台"), this);
    m_consoleAction->setObjectName("showConsoleAction");
    m_consoleAction->setCheckable(true);
    m_consoleAction->setChecked(true);
    m_consoleAction->setShortcut(QKeySequence(QStringLiteral("Ctrl+L")));
    m_consoleAction->setToolTip(tr("显示或隐藏控制台（Ctrl+L）"));
    addAction(m_consoleAction);
    view->addAction(m_consoleAction);
    connect(m_consoleAction, &QAction::triggered, this,
            [this](bool visible)
            {
                m_logDock->setVisible(visible);
                if (visible)
                    m_logDock->raise();
            });
    connect(m_logDock, &QDockWidget::visibilityChanged, this,
            [this](bool visible) { m_consoleAction->setChecked(visible); });
    auto *reset = view->addAction(tr("恢复默认布局"), this, &MainWindow::resetLayout);
    reset->setObjectName("resetLayoutAction");
    m_viewToolbar = addToolBar(tr("视图"));
    m_viewToolbar->setObjectName("viewToolbar");
    m_viewToolbar->setMovable(false);
    m_viewToolbar->setFloatable(false);
    m_viewToolbar->addAction(m_consoleAction);
    m_viewToolbar->addAction(reset);
    auto *searchLog = view->addAction(tr("搜索日志"), this,
                                      [this, tabs, terminalTab, uartTab, canopenTab, quickSettings,
                                       quickTab, quickLogToggle]
                                      {
                                          m_logDock->show();
                                          m_logDock->raise();
                                          if (tabs->currentIndex() == terminalTab || tabs->currentIndex() == canopenTab)
                                              tabs->setCurrentIndex(quickSettings->isHidden() ? uartTab : quickTab);
                                          if (tabs->currentIndex() == quickTab)
                                              quickLogToggle->setChecked(true);
                                          auto *search =
                                              m_logPanel->findChild<QLineEdit *>("logSearch");
                                          search->setFocus();
                                          search->selectAll();
                                      });
    searchLog->setObjectName("searchLogAction");
    searchLog->setShortcut(QKeySequence::Find);
    auto *help = menuBar()->addMenu(tr("帮助"));
    auto *usage = help->addAction(
        tr("操作说明与快捷键"), this,
        [this]
        {
            QDialog dialog(this);
            const auto version = QCoreApplication::applicationVersion();
            dialog.setWindowTitle(version.isEmpty() ? tr("操作说明与快捷键")
                                                   : tr("操作说明与快捷键 · v%1").arg(version));
            dialog.resize(600, 500);
            auto *layout = new QVBoxLayout(&dialog);
            auto *text = new QTextBrowser(&dialog);
            text->setHtml(
                tr("<h3>控制台与调试</h3>"
                   "<p><b>Ctrl+L</b> 显示/隐藏控制台；<b>Ctrl+F</b> 搜索日志；<b>F1</b> "
                   "打开本说明。</p>"
                   "<p>在顶部 CAN 配置连接接口。右侧 CANopen 页签可查看节点心跳、读取 SDO 对象，"
                   "以及按编号或扫描全部 TPDO 读取映射和查看实时值。</p>"
                   "<p>串口发送区支持 UTF-8 文本和 HEX。HEX 示例：<code>AA 55 01</code>，不加 "
                   "0x，也不追加换行。"
                   "收藏和历史只填入编辑框，仍需回车或点击发送。未连接时也可编辑和收藏。</p>"
                   "<p>右侧控制台提供 UART、UART 终端、CANopen 和快速设置。"
                   "连接控制台 UART 后可打开 UART 终端，点击终端直接输入。"
                   "回车和退格的发送格式可选。Ctrl+C 会中断下位机 Shell，"
                   "Ctrl+Shift+C 复制，Ctrl+Shift+V 粘贴。</p>"
                   "<p>日志可按关键字、级别和 RX/TX/系统来源筛选。冻结日志只冻结视图，采集继续；"
                   "缓冲保留最近 2000 条。保存菜单可选择当前筛选或全部缓冲。</p>"
                   "<p>接收显示可选文本、原始 HEX 或关闭。HEX 显示有速率限制，超过时提示省略字节；"
                   "波形解析和会话记录仍完整进行。</p>"
                   "<h3>波形与会话</h3>"
                   "<p>在 CANopen 的 TPDO 页读取映射，给波形通道绑定字段，"
                   "顶部状态会使用同一套绑定。点击「开始记录」即可绘图并保存为 .swave 会话。"
                   "设备以比例上报时可用倍率 100 换算百分数。</p>"
                   "<p>串口列表每 1.5 秒自动刷新。可勾选异常断开后自动重连；手动断开不会重连，"
                   "等待时点击取消重连可停止。优先匹配唯一序列号，无序列号仅尝试原端口。</p>"

                   "<p>通道与坐标可设置五条曲线显示、颜色和三幅图的固定 Y 轴范围；只影响显示。"
                   "添加备注记录当前时间；事件列表可双击跳转。开始/停止、连接/断开和发送命令自动记录。</p>"
                   "<p>事件保存在同名 .swave.events.jsonl 文件中，移动会话时请把两个文件一起带走；"
                   "会话另存为会复制两者。事件不包含设备执行确认。CSV/JSON 导出仍只包含采样数据。</p>"
                   "<p>拖动或滚轮缩放时间轴会冻结波形视图；回到最新恢复跟随。"
                   "Ctrl+滚轮缩放 Y，Shift+拖动平移 Y。区间统计使用全部原始已记录数据。</p>"
                   "<p>查看全程可显示已记录数据的完整时间范围；定位时间可按会话秒数跳转，三幅图同步。</p>"
                   "<p>开启 A/B 测量后依次单击波形选择两个点，自动吸附到最近的原始已记录采样。"
                   "第三次单击重新选择 A。测量详情显示五路 A/B、差值及区间全部原始数据的统计；"
                   "导出 A/B 仅导出闭区间内已记录数据，保留原时间。缺失反馈显示 --，不插值。</p>"
                   "<p>测量期间采集与保存继续，关闭 A/B 测量恢复拖动；恢复跟随、新建或打开会话会清除测量。</p>"
                   "<p>可打开 .swave 历史会话回看。文件菜单可更换目录、另存和导出。</p>"
                   "<p>采集会话中的清理历史会话按钮会先显示数量、大小和文件明细，默认取消。"
                   "确认后永久删除记录目录里的历史会话及配套事件，当前会话和后台使用中的会话会保留。</p>"
                   "<p>波形横轴使用主机接收时间。</p>"));
            layout->addWidget(text);
            auto *buttons = new QDialogButtonBox(QDialogButtonBox::Close, &dialog);
            connect(buttons, &QDialogButtonBox::rejected, &dialog, &QDialog::reject);
            layout->addWidget(buttons);
            dialog.exec();
        });
    usage->setShortcut(QKeySequence::HelpContents);
    m_rawReceiveTimer = new QTimer(this);
    m_rawReceiveTimer->setSingleShot(true);
    m_rawReceiveTimer->setInterval(100);
    connect(m_rawReceiveTimer, &QTimer::timeout, this, &MainWindow::flushRawReceive);
    m_textReceiveTimer = new QTimer(this);
    m_textReceiveTimer->setSingleShot(true);
    m_textReceiveTimer->setInterval(200);
    connect(m_textReceiveTimer, &QTimer::timeout, this, &MainWindow::flushDeviceText);
    connect(m_logPanel, &LogPanel::aboutToSave, this,
            [this]
            {
                flushRawReceive();
                flushDeviceText();
            });
    connect(m_logPanel, &LogPanel::receiveModeChanged, this,
            [this]
            {
                m_rxText.clear();
                clearReceiveBatch();
                m_textReceiveTimer->stop();
            });
    connect(m_recordingPanel, &RecordingPanel::exportRequested, m_wavePanel,
            &WavePanel::exportDataDialog);
    connect(consoleUart, &SerialPanel::dataReceived, this,
            [this](const QByteArray &data)
            {
                if (m_logPanel->receiveMode() == LogPanel::ReceiveMode::Hex)
                    queueRawReceive(data);
                else if (m_logPanel->receiveMode() == LogPanel::ReceiveMode::Text)
                    appendDeviceText(data);
            });
    connect(m_wavePanel, &WavePanel::sessionChanged, this,
            [this]
            {
                m_statusPanel->setReplayMode(m_wavePanel->isPlayback());
                const auto path = m_wavePanel->bufferFileName();
                if (!path.isEmpty())
                    statusBar()->showMessage(tr("%1：%2").arg(
                        m_wavePanel->isPlayback() ? tr("历史会话") : tr("会话保存在"), path));
            });
    connect(m_wavePanel, &WavePanel::storageFailed, this,
            [this](const QString &message)
            {
                LogPanel::error(message);
                m_logDock->show();
                statusBar()->showMessage(tr("保存失败，采集已停止：%1").arg(message));
                // 用排队调用，避免在解析器的帧回调内启动嵌套事件循环。
                QTimer::singleShot(
                    0, this,
                    [this, message]
                    {
                        QMessageBox::warning(
                            this, tr("会话保存失败"),
                            message + tr("\n已停止追加记录。请检查磁盘空间和目录权限；也可通过“文件"
                                         " → 会话另存为”将内存中的数据一并保存到其他磁盘。"));
                    });
            });
    connect(canBus, &CanPanel::connectionChanged, this, [this](bool connected)
    {
        const auto message = connected ? tr("CANopen 接口已连接") : tr("CANopen 接口已断开");
        LogPanel::info(message);
        if (!m_wavePanel->isRecording())
            return;
        m_wavePanel->addSessionEvent(connected ? "connect" : "disconnect", message);
        if (!connected && m_wavePanel->stopRecording() && m_recordingPanel->autoExport())
            autoExportRecording();
    });
    connect(consoleUart, &SerialPanel::connectionChanged, this, [this](bool connected)
    {
        if (!connected)
        {
            flushRawReceive();
            flushDeviceText();
            m_rxText.clear();
        }
        LogPanel::info(connected ? tr("控制台 UART 已连接") : tr("控制台 UART 已断开"));
    });
    connect(m_commandBar, &CommandBar::commandSubmitted, this,
            [this, queueConsoleUart](const QByteArray &payload)
            {
                if (!queueConsoleUart(payload))
                    return;
                const auto data = m_commandBar->isHexMode()
                    ? QStringLiteral("[HEX] ") + QString::fromLatin1(payload.toHex(' ').toUpper())
                    : QString::fromUtf8(payload);
                const auto message = tr("已排队 [UART] ") + data;
                m_commandBar->acceptSubmission();
                logConsoleTransmission(message);
            });
    QSettings settings;
    const bool currentLayout = settings.value("window/layoutVersion", 0).toInt() == kLayoutVersion;
    if (currentLayout && settings.contains("window/geometry"))
        restoreGeometry(settings.value("window/geometry").toByteArray());
    // 升级时只增加一次窗口高度，保留用户的控制台位置和分隔比例。
    if (settings.value("window/heightRevision", 0).toInt() < kWindowHeightRevision)
        resize(width(), qMax(height(), defaultWindowSize(screen()).height()));
    if (currentLayout && settings.contains("window/state"))
        m_applyDefaultConsoleWidth =
            !restoreState(settings.value("window/state").toByteArray(), kLayoutVersion);
    if (currentLayout)
        if (auto *splitter = m_wavePanel->findChild<QSplitter *>("waveSplitter"))
            splitter->restoreState(settings.value("window/waveSplitter").toByteArray());
    m_consoleAction->setChecked(!m_logDock->isHidden());
    statusBar()->showMessage(tr("就绪 · CANopen 控制台可查看 TPDO · 文件菜单可打开历史会话"));
}
MainWindow::~MainWindow() = default;

void MainWindow::showEvent(QShowEvent *event)
{
    QMainWindow::showEvent(event);
    if (m_applyDefaultConsoleWidth)
    {
        m_applyDefaultConsoleWidth = false;
        // 窗口首次完成布局后再分配宽度，避免小的初始尺寸把控制台压回最小宽度。
        QTimer::singleShot(0, this, &MainWindow::sizeConsoleDock);
    }
}

void MainWindow::sizeConsoleDock()
{
    const int preferred = qBound(m_logDock->minimumWidth(), qRound(width() * 0.32), kConsoleWidth);
    resizeDocks({m_logDock}, {preferred}, Qt::Horizontal);
}

void MainWindow::resetLayout()
{
    m_logDock->setFloating(false);
    addDockWidget(Qt::RightDockWidgetArea, m_logDock);
    m_logDock->show();
    m_logDock->raise();
    m_viewToolbar->show();
    resize(width(), qMax(height(), defaultWindowSize(screen()).height()));
    sizeConsoleDock();
    m_wavePanel->resetPlotLayout();
}
void MainWindow::appendDeviceText(const QByteArray &bytes)
{
    for (char ch : bytes)
    {
        const auto c = uchar(ch);
        if (ch == '\n')
        {
            if (!m_rxText.trimmed().isEmpty())
                LogPanel::received(QStringLiteral("[UART] ") + QString::fromUtf8(m_rxText).trimmed());
            m_rxText.clear();
        }
        else if (ch == '\r')
        {
            continue;
        }
        else if (c >= 0x20 || ch == '\t')
        {
            if (m_rxText.size() < 4096)
                m_rxText.append(ch);
            else
            {
                m_rxText.clear();
                LogPanel::warning(tr("设备文本过长，已截断。"));
            }
        }
        else
        {
            m_rxText.clear();
        }
    }
    if (!m_rxText.isEmpty())
        m_textReceiveTimer->start();
    else
        m_textReceiveTimer->stop();
}
void MainWindow::flushDeviceText()
{
    m_textReceiveTimer->stop();
    // UTF-8 被串口分包时保留未完成字符，等待后续字节。
    if (m_logPanel->receiveMode() != LogPanel::ReceiveMode::Text || !m_rxText.isValidUtf8())
        return;
    if (!m_rxText.trimmed().isEmpty())
        LogPanel::received(QStringLiteral("[UART] ") + QString::fromUtf8(m_rxText).trimmed());
    m_rxText.clear();
}
void MainWindow::queueRawReceive(const QByteArray &bytes)
{
    // 只限制调试日志的显示量，不影响完整协议解析和会话归档。
    constexpr int maxBatchBytes = 512;
    const auto retained = qMin(qsizetype(maxBatchBytes) - m_rawReceiveBuffer.size(), bytes.size());
    if (retained > 0)
        m_rawReceiveBuffer.append(bytes.constData(), retained);
    m_rawReceiveOmitted += quint64(bytes.size() - qMax(qsizetype(0), retained));
    if (!m_rawReceiveTimer->isActive())
        m_rawReceiveTimer->start();
}

void MainWindow::flushRawReceive()
{
    if (m_logPanel->receiveMode() == LogPanel::ReceiveMode::Hex)
    {
        for (qsizetype offset = 0; offset < m_rawReceiveBuffer.size(); offset += 32)
            LogPanel::received(
                QStringLiteral("[UART] [HEX] ") +
                QString::fromLatin1(m_rawReceiveBuffer.mid(offset, 32).toHex(' ').toUpper()));
        if (m_rawReceiveOmitted)
            LogPanel::received(tr("HEX 显示限速：本批另有 %1 字节未展示，解析和采集继续。")
                                   .arg(m_rawReceiveOmitted),
                               LogPanel::Level::Warning);
    }
    clearReceiveBatch();
}

void MainWindow::clearReceiveBatch()
{
    m_rawReceiveTimer->stop();
    m_rawReceiveBuffer.clear();
    m_rawReceiveOmitted = 0;
}

void MainWindow::logConsoleTransmission(const QString &message)
{
    if (m_wavePanel->isRecording())
        m_wavePanel->addSessionEvent("command", message);
    LogPanel::transmitted(message);
}

void MainWindow::autoExportRecording()
{
    if (!m_wavePanel->sampleCount() || m_wavePanel->isPlayback())
        return;
    // 会话名包含毫秒和随机后缀；重复导出不会覆盖已有文件。
    const auto path = m_wavePanel->bufferFileName();
    const auto csv = QFileInfo(path).absolutePath() + "/" + QFileInfo(path).completeBaseName() +
                     "_" + QDateTime::currentDateTime().toString("HHmmsszzz") + ".csv";
    m_wavePanel->exportDataTo(csv);
}
void MainWindow::updateProjectTitle()
{
    const auto dirty = m_project->isDirty() ? QStringLiteral(" ·未保存") : QString();
    setWindowTitle(tr("迹波 · 设备数据采集与波形分析") + QStringLiteral(" — ") +
                   m_project->displayName() + dirty);
}

bool MainWindow::confirmDiscardProject()
{
    if (!m_project->isDirty())
        return true;
    const auto choice = QMessageBox::question(
        this, tr("工程有未保存的改动"),
        tr("工程「%1」的改动还没保存。").arg(m_project->displayName()),
        QMessageBox::Save | QMessageBox::Discard | QMessageBox::Cancel, QMessageBox::Save);
    if (choice == QMessageBox::Cancel)
        return false;
    if (choice == QMessageBox::Discard)
        return true;
    if (m_project->projectPath().isEmpty())
    {
        saveProjectAs();
        return !m_project->isDirty(); // 用户取消另存时不继续丢弃
    }
    QString error;
    if (!m_project->saveProject(error))
    {
        QMessageBox::warning(this, tr("保存工程失败"), error);
        return false;
    }
    return true;
}

void MainWindow::newProject()
{
    if (!confirmDiscardProject())
        return;
    // 回到默认工作台：复现重构前那套五路信号 + 三张图 + 状态卡 + NMT/SYNC 指令。
    m_project->newProject();
}

void MainWindow::openProject()
{
    if (!confirmDiscardProject())
        return;
    const auto path = QFileDialog::getOpenFileName(this, tr("打开工程"), QString(),
                                                   tr("工程配置 (*.json);;所有文件 (*)"));
    if (path.isEmpty())
        return;
    QString error;
    if (!m_project->loadProject(path, error))
        QMessageBox::warning(this, tr("打开工程失败"), error);
}

void MainWindow::saveProject()
{
    if (m_project->projectPath().isEmpty())
    {
        saveProjectAs();
        return;
    }
    QString error;
    if (!m_project->saveProject(error))
        QMessageBox::warning(this, tr("保存工程失败"), error);
}

void MainWindow::saveProjectAs()
{
    const auto current = m_project->projectPath();
    const auto path = QFileDialog::getSaveFileName(
        this, tr("工程另存为"), current.isEmpty() ? QStringLiteral("工作台.json") : current,
        tr("工程配置 (*.json)"));
    if (path.isEmpty())
        return;
    QString error;
    if (!m_project->saveProjectAs(path, error))
        QMessageBox::warning(this, tr("保存工程失败"), error);
}

void MainWindow::closeEvent(QCloseEvent *event)
{
    if (!m_wavePanel->stopRecording())
    {
        QMessageBox::warning(this, tr("退出前保存失败"),
                             tr("尚有采样数据或会话事件未能写入。请释放磁盘空间后重试，或使用“文件 → "
                                "会话另存为”保存到其他磁盘。\n会话文件：%1")
                                 .arg(m_wavePanel->bufferFileName()));
        event->ignore();
        return;
    }
    m_wavePanel->cancelExport();
    QSettings settings;
    settings.setValue("window/geometry", saveGeometry());
    settings.setValue("window/layoutVersion", kLayoutVersion);
    settings.setValue("window/heightRevision", kWindowHeightRevision);
    settings.setValue("window/state", saveState(kLayoutVersion));
    if (auto *splitter = m_wavePanel->findChild<QSplitter *>("waveSplitter"))
        settings.setValue("window/waveSplitter", splitter->saveState());
    event->accept();
}
