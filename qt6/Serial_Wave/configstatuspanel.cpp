#include "configstatuspanel.h"
#include "canpanel.h"
#include "serialpanel.h"
#include "statuspanel.h"
#include "recordingpanel.h"
#include <QFrame>
#include <QLabel>
#include <QBoxLayout>
#include <QTabWidget>

ConfigStatusPanel::ConfigStatusPanel(QWidget *parent)
    : QWidget(parent)
{
    auto *layout = new QHBoxLayout(this);
    layout->setContentsMargins(0, 0, 0, 0);
    layout->setSpacing(8);
    layout->addWidget(createConfigWidget(), 3);
    m_recordingPanel = new RecordingPanel(this);
    m_recordingPanel->setProperty("workspaceCard", true);
    m_recordingPanel->setAttribute(Qt::WA_StyledBackground);
    layout->addWidget(m_recordingPanel, 2);
    m_statusPanel = new StatusPanel(this);
    m_statusPanel->setProperty("workspaceCard", true);
    m_statusPanel->setAttribute(Qt::WA_StyledBackground);
    layout->addWidget(m_statusPanel, 5);
}
QWidget* ConfigStatusPanel::createConfigWidget()
{
    auto *card = new QFrame(this);
    card->setProperty("workspaceCard", true);
    auto *cardLayout = new QVBoxLayout(card);
    cardLayout->setContentsMargins(8, 8, 8, 3);
    cardLayout->setSpacing(3);
    auto *title = new QLabel(tr("通信配置"), card);
    title->setObjectName("panelTitle");
    cardLayout->addWidget(title);
    auto *config = new QTabWidget(card);
    config->setObjectName("communicationConfigTabs");
    config->setDocumentMode(true);
    m_canPanel = new CanPanel(config);
    m_canPanel->setObjectName("canConfigPanel");
    config->addTab(m_canPanel, tr("CAN 配置"));

    m_consoleSerialPanel = new SerialPanel(config, {}, QStringLiteral("console/uart"));
    m_consoleSerialPanel->setObjectName("consoleUartPanel");
    const int uartIndex = config->addTab(m_consoleSerialPanel, tr("UART 控制台"));
    connect(m_consoleSerialPanel, &SerialPanel::connectionChanged, config,
            [config, uartIndex](bool connected)
            {
                config->setTabText(uartIndex, connected ? tr("UART 控制台 · 在线") : tr("UART 控制台"));
            });
    cardLayout->addWidget(config);
    return card;
}

CanPanel* ConfigStatusPanel::canPanel() const
{
    return m_canPanel;
}
SerialPanel* ConfigStatusPanel::consoleSerialPanel() const
{
    return m_consoleSerialPanel;
}
StatusPanel* ConfigStatusPanel::statusPanel() const
{
    return m_statusPanel;
}
RecordingPanel* ConfigStatusPanel::recordingPanel() const
{
    return m_recordingPanel;
}
