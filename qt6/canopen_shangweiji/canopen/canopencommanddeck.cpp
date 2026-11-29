#include "canopencommanddeck.h"
#include "canframe.h"
#include "canopenclient.h"
#include "canopensdopanel.h"
#include "project/projectcontext.h"

#include <QGridLayout>
#include <QLabel>
#include <QMessageBox>
#include <QPushButton>
#include <QRegularExpression>
#include <QScrollArea>
#include <QVBoxLayout>

namespace
{
constexpr int buttonsPerRow = 2;

// CANopen 是小端序，原始位模式按字节展开即可。
QByteArray packLittleEndian(quint64 bits, int bytes)
{
    QByteArray payload;
    payload.reserve(bytes);
    for (int i = 0; i < bytes; ++i)
        payload.append(char((bits >> (8 * i)) & 0xFF));
    return payload;
}

quint64 unpackLittleEndian(const QByteArray &payload)
{
    quint64 bits = 0;
    for (int i = 0; i < payload.size(); ++i)
        bits |= quint64(quint8(payload[i])) << (8 * i);
    return bits;
}

// 解析 "150" / "0x96" 这类文本为无符号整数。
bool parseNumber(const QString &text, quint64 &out)
{
    const auto value = text.trimmed();
    if (value.isEmpty())
        return false;
    bool ok = false;
    if (value.startsWith(QStringLiteral("0x"), Qt::CaseInsensitive))
    {
        out = value.mid(2).toULongLong(&ok, 16);
        return ok;
    }
    out = value.toULongLong(&ok, 10);
    return ok;
}
} // namespace

CanopenCommandDeck::CanopenCommandDeck(CanopenClient *client, CanopenSdoPanel *dictionary,
                                       ProjectContext *project, QWidget *parent)
    : QWidget(parent), m_client(client), m_dictionary(dictionary), m_project(project)
{
    auto *layout = new QVBoxLayout(this);
    layout->setContentsMargins(0, 0, 0, 0);

    m_summary = new QLabel(this);
    m_summary->setObjectName("commandDeckSummary");
    m_summary->setWordWrap(true);
    layout->addWidget(m_summary);

    auto *area = new QScrollArea(this);
    area->setWidgetResizable(true);
    area->setFrameShape(QFrame::NoFrame);
    auto *host = new QWidget(area);
    m_grid = new QGridLayout(host);
    m_grid->setContentsMargins(0, 0, 0, 0);
    m_grid->setSpacing(6);
    area->setWidget(host);
    layout->addWidget(area, 1);

    m_result = new QLabel(this);
    m_result->setObjectName("commandDeckResult");
    m_result->setWordWrap(true);
    m_result->setTextInteractionFlags(Qt::TextSelectableByMouse);
    layout->addWidget(m_result);

    connect(m_project, &ProjectContext::configChanged, this, &CanopenCommandDeck::rebuild);
    connect(m_client, &CanopenClient::nodeStateChanged, this, [this](CanopenClient::NodeState) { refreshEnabled(); });
    connect(m_client, &CanopenClient::pdoMappingsChanged, this, [this] { refreshEnabled(); });
    connect(m_client, &CanopenClient::syncStatusChanged, this, [this](const QString &) { refreshEnabled(); });
    connect(m_client, &CanopenClient::nmtFeedback, this, [this](const QString &message) { report(message); });
    connect(m_client, &CanopenClient::readFinished, this,
            [this](const QByteArray &value, const QString &error)
            {
                if (m_pending < 0)
                    return; // 别的面板发起的读取，不在这里显示
                const auto command = m_commands.value(m_pending);
                m_pending = -1;
                if (!error.isEmpty())
                {
                    report(error, true);
                }
                else
                {
                    const auto *object = m_dictionary->dictionary().find(command.index, command.subindex);
                    const auto width = value.size() * 8;
                    const auto text = object ? object->formatValue(unpackLittleEndian(value), width) : QString();
                    report(text.isEmpty()
                               ? tr("%1 读回 %2").arg(command.label).arg(QString::fromLatin1(value.toHex(' ').toUpper()))
                               : tr("%1 → %2").arg(command.label, text));
                }
                refreshEnabled();
            });
    connect(m_client, &CanopenClient::writeFinished, this,
            [this](const QString &error)
            {
                if (m_pending < 0)
                    return;
                const auto command = m_commands.value(m_pending);
                m_pending = -1;
                if (error.isEmpty())
                    report(tr("%1 已写入，设备确认").arg(command.label));
                else
                    report(error, true);
                refreshEnabled();
            });

    rebuild();
}

void CanopenCommandDeck::rebuild()
{
    m_pending = -1;
    while (auto *item = m_grid->takeAt(0))
    {
        if (auto *widget = item->widget())
        {
            // 先脱离父控件再延迟销毁：deleteLater 要等事件循环，
            // 在那之前旧按钮仍是子控件，会被 findChildren 当成现存按钮，
            // 配置连续变化时也会短暂堆积。setParent(nullptr) 立刻摘掉。
            widget->setParent(nullptr);
            widget->deleteLater();
        }
        delete item;
    }
    m_buttons.clear();
    m_commands = m_project->config().commands;

    const auto &config = m_project->config();
    int guarded = 0;
    for (const auto &command : m_commands)
        if (command.requireConfirm)
            ++guarded;
    m_summary->setText(tr("工程「%1」· %2 个指令%3")
                           .arg(config.name.isEmpty() ? m_project->displayName() : config.name)
                           .arg(m_commands.size())
                           .arg(guarded ? tr("（%1 个需确认）").arg(guarded) : QString()));

    for (int row = 0; row < m_commands.size(); ++row)
    {
        const auto &command = m_commands[row];
        auto *button = new QPushButton(command.label.isEmpty() ? tr("(未命名)") : command.label, this);
        button->setObjectName(QStringLiteral("commandDeckButton_%1").arg(command.id));
        button->setToolTip(command.requireConfirm ? tr("执行前会要求确认") : QString());
        connect(button, &QPushButton::clicked, this, [this, row] { run(row); });
        m_grid->addWidget(button, row / buttonsPerRow, row % buttonsPerRow);
        m_buttons.append(button);
    }
    if (m_commands.isEmpty())
    {
        auto *empty = new QLabel(tr("工程里没有配置快捷指令。\n在 commands 里加一条，或用「工程 → 打开」换一份配置。"), this);
        empty->setWordWrap(true);
        m_grid->addWidget(empty, 0, 0, 1, buttonsPerRow);
    }
    refreshEnabled();
    if (!m_result->text().isEmpty())
        m_result->clear();
}

void CanopenCommandDeck::refreshEnabled()
{
    const bool sdoReady = m_client->canReadSdo();
    const bool rpdoReady = m_client->canSendRpdo();
    for (int i = 0; i < m_buttons.size(); ++i)
    {
        const auto &command = m_commands.value(i);
        QString reason;
        bool enabled = true;
        switch (command.kind)
        {
        case CommandKind::SdoRead:
        case CommandKind::SdoWrite:
        case CommandKind::Nmt:
        case CommandKind::SyncOnce:
        case CommandKind::SyncStart:
        case CommandKind::SyncStop:
            enabled = sdoReady;
            if (!enabled)
                reason = tr("请先在「CAN 配置」连接总线");
            break;
        case CommandKind::RpdoSend:
            enabled = rpdoReady;
            if (!enabled)
                reason = tr("需要先读取 RPDO 映射");
            break;
        case CommandKind::UartText:
        case CommandKind::UartHex:
            // 串口面板不在 CANopen 控制台里，接线由 MainWindow 负责。
            enabled = false;
            reason = tr("UART 指令由串口面板执行，尚未接线");
            break;
        }
        if (m_pending >= 0)
        {
            enabled = false;
            reason = tr("有 SDO 操作进行中");
        }
        m_buttons[i]->setEnabled(enabled);
        m_buttons[i]->setToolTip(reason);
    }
}

bool CanopenCommandDeck::selectNodeFor(const CommandDefinition &command, QString &error)
{
    // node 为 0 表示跟随控制台当前选中的节点。
    if (command.node == 0)
        return true;
    const auto node = formatCanopenNodeId(command.node);
    if (!m_client->canSelectNode())
    {
        error = tr("有操作进行中，暂时无法切换到节点 %1").arg(node);
        return false;
    }
    if (!m_client->selectNode(command.node))
    {
        error = tr("无法切换到节点 %1（总线未连接或节点号超出 0x01～0x7F）").arg(node);
        return false;
    }
    return true;
}

QByteArray CanopenCommandDeck::sdoPayload(const CommandDefinition &command, QString &error) const
{
    const auto *object = m_dictionary->dictionary().find(command.index, command.subindex);
    if (object && object->storageBytes() > 0)
    {
        const auto bits = object->parseValue(command.valueText, object->storageBytes() * 8);
        if (!bits)
        {
            error = tr("「%1」不是 %2 能表示的值").arg(command.valueText, object->typeName());
            return {};
        }
        return packLittleEndian(*bits, object->storageBytes());
    }
    // 字典里没有这个对象（未导入 EDS）：退化成直接写十六进制字节，
    // 和对象字典页的输入格式一致，例如 "96 00"。
    static const QRegularExpression hexBytes(QStringLiteral(R"(^(?:[0-9A-Fa-f]{2}\s*){1,8}$)"));
    const auto text = command.valueText.trimmed();
    if (hexBytes.match(text).hasMatch())
        return QByteArray::fromHex(text.toLatin1());
    error = tr("对象字典里没有 %1:%2，无法判断字节数。"
               "请导入 EDS，或把 valueText 写成十六进制字节（例如 \"96 00\"）。")
                .arg(command.index, 4, 16, QLatin1Char('0'))
                .arg(command.subindex);
    return {};
}

void CanopenCommandDeck::report(const QString &text, bool isError)
{
    m_result->setText(text);
    m_result->setStyleSheet(isError ? QStringLiteral("color: #E5484D;") : QString());
}

void CanopenCommandDeck::run(int row)
{
    const auto command = m_commands.value(row);
    if (command.label.isEmpty())
        return;

    if (command.requireConfirm)
    {
        const auto text = command.confirmText.isEmpty()
                              ? tr("「%1」会改变设备状态，确认执行？").arg(command.label)
                              : command.confirmText;
        if (QMessageBox::question(this, tr("确认执行"), text, QMessageBox::Yes | QMessageBox::No,
                                  QMessageBox::No) != QMessageBox::Yes)
        {
            report(tr("已取消：%1").arg(command.label));
            return;
        }
    }

    QString error;
    if (!selectNodeFor(command, error))
    {
        report(error, true);
        return;
    }

    switch (command.kind)
    {
    case CommandKind::SdoRead:
        m_pending = row;
        report(tr("正在读取 %1…").arg(command.label));
        if (!m_client->readObject(command.index, command.subindex))
        {
            m_pending = -1;
            report(tr("无法发起读取：总线未连接或已有操作进行中"), true);
        }
        break;
    case CommandKind::SdoWrite:
    {
        const auto payload = sdoPayload(command, error);
        if (payload.isEmpty())
        {
            report(error, true);
            break;
        }
        m_pending = row;
        report(tr("正在写入 %1（%2 字节）…").arg(command.label).arg(payload.size()));
        if (!m_client->writeObject(command.index, command.subindex, payload))
        {
            m_pending = -1;
            report(tr("无法发起写入：总线未连接、对象只读或已有操作进行中"), true);
        }
        break;
    }
    case CommandKind::RpdoSend:
    {
        QList<quint64> values;
        bool parsed = true;
        for (const auto &text : command.fieldValues)
        {
            quint64 value = 0;
            if (!parseNumber(text, value))
            {
                report(tr("字段值「%1」无法解析成整数").arg(text), true);
                parsed = false;
                break;
            }
            values.append(value);
        }
        if (parsed)
            report(m_client->sendRpdo(command.pdoNumber, values));
        break;
    }
    case CommandKind::Nmt:
    {
        using Nmt = CanopenClient::NmtCommand;
        const auto value = command.nmtCommand;
        if (value != int(Nmt::Start) && value != int(Nmt::Stop) && value != int(Nmt::PreOperational) &&
            value != int(Nmt::ResetNode) && value != int(Nmt::ResetCommunication))
        {
            report(tr("nmtCommand %1 无效，可用值：1/2/128/129/130").arg(value), true);
            break;
        }
        report(m_client->sendNmt(Nmt(value)));
        break;
    }
    case CommandKind::SyncOnce:
        report(m_client->sendSync());
        break;
    case CommandKind::SyncStart:
        report(m_client->startPeriodicSync(command.syncPeriodMs, command.syncOverflow));
        break;
    case CommandKind::SyncStop:
        m_client->stopPeriodicSync();
        report(tr("已停止周期 SYNC"));
        break;
    case CommandKind::UartText:
    case CommandKind::UartHex:
    {
        const bool hex = command.kind == CommandKind::UartHex;
        QByteArray payload = hex ? QByteArray::fromHex(command.payload.simplified().remove(QLatin1Char(' ')).toLatin1())
                                 : command.payload.toUtf8();
        if (!hex && command.appendNewline)
            payload.append('\n');
        emit uartCommandRequested(payload, hex);
        report(tr("%1 已交给串口面板").arg(command.label));
        break;
    }
    }
    refreshEnabled();
}
