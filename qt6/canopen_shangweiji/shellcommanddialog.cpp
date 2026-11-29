#include "shellcommanddialog.h"

#include <QDialogButtonBox>
#include <QHeaderView>
#include <QLabel>
#include <QPushButton>
#include <QRegularExpression>
#include <QTableWidget>
#include <QTimer>
#include <QVBoxLayout>

namespace
{
constexpr qsizetype maxReportBytes = 64 * 1024;
constexpr int replyTimeoutMs = 5000;
}

ShellCommandDialog::ShellCommandDialog(QWidget *parent) : QDialog(parent)
{
    setObjectName("shellCommandDialog");
    setWindowTitle(tr("下位机命令列表"));
    resize(720, 440);
    auto *layout = new QVBoxLayout(this);
    m_status = new QLabel(this);
    m_status->setObjectName("shellCommandStatus");
    m_status->setWordWrap(true);
    layout->addWidget(m_status);

    m_table = new QTableWidget(0, 2, this);
    m_table->setObjectName("shellCommandTable");
    m_table->setHorizontalHeaderLabels({tr("命令"), tr("用法")});
    m_table->setEditTriggers(QAbstractItemView::NoEditTriggers);
    m_table->setSelectionBehavior(QAbstractItemView::SelectRows);
    m_table->setAlternatingRowColors(true);
    m_table->setWordWrap(true);
    m_table->verticalHeader()->hide();
    auto *columns = m_table->horizontalHeader();
    columns->setDefaultAlignment(Qt::AlignLeft | Qt::AlignVCenter);
    columns->setMinimumSectionSize(96);
    columns->setSectionResizeMode(0, QHeaderView::ResizeToContents);
    columns->setSectionResizeMode(1, QHeaderView::Stretch);
    connect(columns, &QHeaderView::sectionResized, m_table, &QTableWidget::resizeRowsToContents);
    layout->addWidget(m_table, 1);

    auto *buttons = new QDialogButtonBox(QDialogButtonBox::Close, this);
    buttons->button(QDialogButtonBox::Close)->setText(tr("关闭"));
    m_refresh = buttons->addButton(tr("重新获取"), QDialogButtonBox::ActionRole);
    m_refresh->setEnabled(false);
    connect(m_refresh, &QPushButton::clicked, this, &ShellCommandDialog::query);
    connect(buttons, &QDialogButtonBox::rejected, this, &QDialog::reject);
    layout->addWidget(buttons);
    m_timeout = new QTimer(this);
    m_timeout->setSingleShot(true);
    connect(m_timeout, &QTimer::timeout, this, [this]
    {
        finish(tr("等待 shell-info 回复超时，请确认下位机支持此命令。"));
    });
    setConnected(false);
}

void ShellCommandDialog::setConnected(bool connected)
{
    m_connected = connected;
    if (m_timeout->isActive())
    {
        if (!connected)
            finish(tr("控制台连接已断开，查询已停止。"));
        return;
    }
    m_table->setRowCount(0);
    m_refresh->setEnabled(connected);
    m_status->setText(connected ? tr("可获取当前设备的命令列表。") : tr("请先连接控制台 UART"));
}

void ShellCommandDialog::query()
{
    if (!m_connected || m_timeout->isActive())
        return;
    m_table->setRowCount(0);
    m_rows.clear();
    m_pending.clear();
    m_receivedBytes = 0;
    m_inReport = false;
    m_refresh->setEnabled(false);
    m_status->setText(tr("正在读取 shell-info…"));
    m_timeout->start(replyTimeoutMs);
    emit queryRequested();
}

void ShellCommandDialog::sendFailed(const QString &error)
{
    finish(error.isEmpty() ? tr("shell-info 未完整排队，请检查控制台连接。") : error);
}

void ShellCommandDialog::receive(const QByteArray &bytes)
{
    if (m_timeout->isActive())
        consumeBytes(bytes);
}

void ShellCommandDialog::consumeBytes(const QByteArray &bytes)
{
    if (bytes.size() > maxReportBytes - m_receivedBytes)
    {
        finish(tr("shell-info 回复超过大小限制。"));
        return;
    }
    m_receivedBytes += bytes.size();
    const auto previousSize = m_pending.size();
    m_pending.append(bytes);
    qsizetype start = 0;
    for (qsizetype i = previousSize; i < m_pending.size(); ++i)
    {
        if (m_pending[i] != '\r' && m_pending[i] != '\n')
            continue;
        if (i > start)
            handleLine(m_pending.mid(start, i - start));
        if (!m_timeout->isActive())
            return;
        start = i + 1;
    }
    m_pending.remove(0, start);
}

void ShellCommandDialog::handleLine(const QByteArray &raw)
{
    const auto line = raw.trimmed();
    if (line == "shell-info begin")
    {
        m_inReport = true;
        m_rows.clear();
        return;
    }
    if (!m_inReport)
    {
        if (line == "unknown command")
            finish(tr("下位机回复未知命令，当前固件可能不支持 shell-info。"));
        return;
    }
    if (line == "shell-info end")
    {
        m_table->setRowCount(int(m_rows.size()));
        for (int row = 0; row < m_table->rowCount(); ++row)
            for (int col = 0; col < m_table->columnCount(); ++col)
                m_table->setItem(row, col, new QTableWidgetItem(m_rows[row][col]));
        m_table->resizeRowsToContents();
        finish(tr("已获取 %1 条命令").arg(m_table->rowCount()));
        return;
    }
    static const QRegularExpression command(QStringLiteral(
        "^command name=(\\S+) (?:opcode=(?:none|0[xX][0-9A-Fa-f]{2}) )?help=(.*)$"));
    const auto match = command.match(QString::fromUtf8(line));
    if (match.hasMatch())
        m_rows.append({match.captured(1), match.captured(2)});
}

void ShellCommandDialog::finish(const QString &message)
{
    m_timeout->stop();
    m_pending.clear();
    m_rows.clear();
    m_refresh->setEnabled(m_connected);
    m_status->setText(message);
}
