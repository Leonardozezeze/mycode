#include "canopenrpdopanel.h"
#include "canopenobjectdictionary.h"
#include "canopensdopanel.h"
#include "canframe.h"

#include <QComboBox>
#include <QFormLayout>
#include <QHeaderView>
#include <QLabel>
#include <QPushButton>
#include <QSignalBlocker>
#include <QSpinBox>
#include <QTableWidget>
#include <QVBoxLayout>

CanopenRpdoPanel::CanopenRpdoPanel(CanopenClient *client, CanopenSdoPanel *dictionary, QWidget *parent)
    : QWidget(parent), m_client(client), m_dictionary(dictionary)
{
    auto *layout = new QVBoxLayout(this);
    auto *top = new QHBoxLayout;
    m_readNumber = new QSpinBox(this);
    m_readNumber->setRange(0, CanopenClient::maxPdoNumber);
    m_readNumber->setSpecialValueText(tr("全部 RPDO"));
    m_readNumber->setPrefix(tr("RPDO "));
    m_readNumber->setAccessibleName(tr("读取映射的 RPDO 编号"));
    m_readNumber->setObjectName("canopenRpdoNumber");
    top->addWidget(m_readNumber);
    m_scan = new QPushButton(tr("读取映射"), this);
    m_scan->setObjectName("canopenReadRpdo");
    top->addWidget(m_scan);
    top->addStretch();
    layout->addLayout(top);
    m_pdo = new QComboBox(this);
    m_pdo->setObjectName("canopenRpdoSelection");
    m_pdo->setPlaceholderText(tr("选择发送的 RPDO"));
    m_pdo->setAccessibleName(m_pdo->placeholderText());
    layout->addWidget(m_pdo);
    m_parameters = new QLabel(this);
    m_parameters->setObjectName("canopenRpdoParameters");
    m_parameters->setWordWrap(true);
    layout->addWidget(m_parameters);

    m_fields = new QTableWidget(0, 4, this);
    m_fields->setObjectName("canopenRpdoFields");
    m_fields->setHorizontalHeaderLabels({tr("对象"), tr("位宽"), tr("类型"), tr("发送值")});
    m_fields->setAlternatingRowColors(true);
    m_fields->verticalHeader()->hide();
    m_fields->horizontalHeader()->setSectionResizeMode(QHeaderView::ResizeToContents);
    m_fields->horizontalHeader()->setStretchLastSection(true);
    layout->addWidget(m_fields, 1);

    m_preview = new QLabel(this);
    m_preview->setObjectName("canopenRpdoPreview");
    m_preview->setWordWrap(true);
    m_preview->setTextInteractionFlags(Qt::TextSelectableByMouse);
    layout->addWidget(m_preview);
    auto *actions = new QHBoxLayout;
    m_send = new QPushButton(tr("发送 RPDO"), this);
    m_send->setObjectName("canopenSendRpdo");
    actions->addWidget(m_send);
    m_sync = new QPushButton(tr("发送单次 SYNC"), this);
    m_sync->setObjectName("canopenSendSync");
    m_sync->setToolTip(tr("发送标准 COB-ID 0x080 的空数据帧"));
    actions->addWidget(m_sync);
    actions->addStretch();
    layout->addLayout(actions);
    m_result = new QLabel(this);
    m_result->setWordWrap(true);
    layout->addWidget(m_result);
    auto *syncControls = new QFormLayout;
    m_syncPeriod = new QSpinBox(this);
    m_syncPeriod->setObjectName("canopenSyncPeriod");
    m_syncPeriod->setRange(1, 60000);
    m_syncPeriod->setValue(100);
    m_syncPeriod->setSuffix(QStringLiteral(" ms"));
    syncControls->addRow(tr("SYNC 周期"), m_syncPeriod);
    m_syncOverflow = new QSpinBox(this);
    m_syncOverflow->setObjectName("canopenSyncOverflow");
    m_syncOverflow->setRange(0, 240);
    m_syncOverflow->setSpecialValueText(tr("无计数器"));
    m_syncOverflow->setToolTip(tr("应与接收节点的 0x1019 配置一致，计数上限为 2～240。"));
    syncControls->addRow(tr("计数上限"), m_syncOverflow);
    m_periodicSync = new QPushButton(this);
    m_periodicSync->setObjectName("canopenPeriodicSync");
    syncControls->addRow(m_periodicSync);
    layout->addLayout(syncControls);
    auto *syncStatus = new QLabel(this);
    syncStatus->setObjectName("canopenPeriodicSyncStatus");
    syncStatus->setWordWrap(true);
    layout->addWidget(syncStatus);

    connect(m_scan, &QPushButton::clicked, this, [this]
    {
        m_client->readRpdoMappings(m_readNumber->value());
    });
    connect(m_pdo, &QComboBox::currentIndexChanged, this, &CanopenRpdoPanel::rebuildFields);
    connect(m_client, &CanopenClient::rpdoMappingsChanged, this, &CanopenRpdoPanel::rebuildRpdoList);
    connect(m_dictionary, &CanopenSdoPanel::dictionaryChanged, this, &CanopenRpdoPanel::rebuildFields);
    connect(m_fields, &QTableWidget::cellChanged, this, &CanopenRpdoPanel::refreshControls);
    connect(m_send, &QPushButton::clicked, this, [this]
    {
        const auto values = fieldValues();
        if (!values)
            return;
        const auto error = m_client->sendRpdo(m_pdo->currentData().toInt(), *values);
        m_result->setText(error.isEmpty() ? tr("RPDO 已交给 CAN 接口") : tr("RPDO 发送失败 · %1").arg(error));
    });
    connect(m_sync, &QPushButton::clicked, this, [this]
    {
        const auto error = m_client->sendSync();
        m_result->setText(error.isEmpty() ? tr("SYNC 0x080 · 0 字节帧已交给 CAN 接口")
                                          : tr("SYNC 发送失败 · %1").arg(error));
    });
    connect(m_syncOverflow, &QSpinBox::valueChanged, this, &CanopenRpdoPanel::refreshControls);
    connect(m_periodicSync, &QPushButton::clicked, this, [this, syncStatus]
    {
        if (m_client->periodicSyncRunning())
            m_client->stopPeriodicSync();
        else
        {
            const auto error = m_client->startPeriodicSync(m_syncPeriod->value(), m_syncOverflow->value());
            if (!error.isEmpty())
                syncStatus->setText(error);
        }
    });
    connect(m_client, &CanopenClient::syncStatusChanged, this, [this, syncStatus](const QString &message)
    {
        syncStatus->setText(message);
        refreshControls();
    });
    rebuildRpdoList();
}

void CanopenRpdoPanel::rebuildRpdoList()
{
    const QSignalBlocker blocker(m_pdo);
    m_pdo->clear();
    int firstEnabled = -1;
    const auto &pdos = m_client->rpdos();
    for (auto it = pdos.cbegin(); it != pdos.cend(); ++it)
    {
        if (firstEnabled == -1 && !it->fields.isEmpty())
            firstEnabled = m_pdo->count();
        m_pdo->addItem(tr("RPDO %1").arg(it.key() + 1), it.key());
    }
    m_pdo->setCurrentIndex(firstEnabled == -1 && m_pdo->count() > 0 ? 0 : firstEnabled);
    m_pdo->setEnabled(m_pdo->count() > 0);
    rebuildFields();
}

const CanopenClient::Pdo *CanopenRpdoPanel::selectedPdo() const
{
    if (m_pdo->currentIndex() < 0)
        return nullptr;
    const auto &pdos = m_client->rpdos();
    const auto it = pdos.constFind(m_pdo->currentData().toInt());
    return it == pdos.cend() ? nullptr : &it.value();
}

void CanopenRpdoPanel::rebuildFields()
{
    const QSignalBlocker blocker(m_fields);
    const auto *pdo = selectedPdo();
    m_fields->setRowCount(0);
    m_result->clear();
    QStringList details;
    if (!m_client->rpdoReadError().isEmpty())
        details.append(tr("读取中断 · %1").arg(m_client->rpdoReadError()));
    if (m_client->readingRpdoMappings())
        details.append(tr("正在读取 RPDO 映射…"));
    else if (pdo && !pdo->status.isEmpty())
        details.append(pdo->status);
    else if (pdo)
    {
        details.append(tr("%1 · %2 个字段 · %3")
            .arg(formatStandardCanId(pdo->cobId)).arg(pdo->fields.size()).arg(pdo->parametersText()));
        for (const auto &field : pdo->fields)
        {
            const auto *object = m_dictionary->dictionary().find(field.index, field.subindex);
            const auto type = object ? object->typeName() : QString{};
            const int row = m_fields->rowCount();
            m_fields->insertRow(row);
            const QStringList values{canopenObjectAddress(field.index, field.subindex), QString::number(field.bits),
                                     type.isEmpty() ? tr("原始 HEX") : type};
            for (int column = 0; column < values.size(); ++column)
            {
                auto *item = new QTableWidgetItem(values[column]);
                item->setFlags(item->flags() & ~Qt::ItemIsEditable);
                m_fields->setItem(row, column, item);
            }
            if (object)
                m_fields->item(row, 0)->setToolTip(object->name);
            auto *input = new QTableWidgetItem;
            input->setToolTip(tr("输入该类型的值，或以 0x 开头输入原始位值"));
            m_fields->setItem(row, 3, input);
        }
    }
    else if (details.isEmpty())
        details.append(tr("暂无 RPDO 映射"));
    m_parameters->setText(details.join(u'\n'));
    refreshControls();
}

std::optional<QList<quint64>> CanopenRpdoPanel::fieldValues() const
{
    const auto *pdo = selectedPdo();
    if (!pdo || m_fields->rowCount() == 0 || m_fields->rowCount() != pdo->fields.size())
        return std::nullopt;
    QList<quint64> values;
    const CanopenObject rawObject;
    for (int row = 0; row < m_fields->rowCount(); ++row)
    {
        const auto &field = pdo->fields[row];
        const auto *object = m_dictionary->dictionary().find(field.index, field.subindex);
        const auto value = (object ? *object : rawObject).parseValue(m_fields->item(row, 3)->text(), field.bits);
        if (!value)
            return std::nullopt;
        values.append(*value);
    }
    return values;
}

void CanopenRpdoPanel::refreshControls()
{
    const bool ready = m_client->canReadSdo();
    const bool running = m_client->periodicSyncRunning();
    m_scan->setEnabled(ready);
    m_readNumber->setEnabled(ready);
    m_sync->setEnabled(ready && !running);
    m_syncPeriod->setEnabled(!running);
    m_syncOverflow->setEnabled(!running);
    m_periodicSync->setEnabled(running || (ready && m_syncOverflow->value() != 1));
    m_periodicSync->setText(running ? tr("停止周期 SYNC") : tr("启动周期 SYNC"));
    const auto *pdo = selectedPdo();
    const auto values = fieldValues();
    const auto payload = pdo && values ? pdo->packValues(*values) : QByteArray{};
    m_send->setEnabled(m_client->canSendRpdo() && !payload.isEmpty());
    if (!payload.isEmpty())
        m_preview->setText(tr("%1 [%2] %3").arg(formatStandardCanId(pdo->cobId)).arg(payload.size())
            .arg(QString::fromLatin1(payload.toHex(' ').toUpper())));
    else if (m_fields->rowCount() > 0)
        m_preview->setText(tr("填写所有字段以预览 · 未知类型用 0x 开头的原始位值"));
    else
        m_preview->clear();
    m_send->setToolTip(m_client->nodeState() == CanopenClient::NodeState::PreOperational ||
                       m_client->nodeState() == CanopenClient::NodeState::Stopped
        ? tr("请先将节点切换到运行状态") : QString{});
}
