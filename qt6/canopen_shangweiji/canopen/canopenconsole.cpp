#include "canopenconsole.h"
#include "canopenclient.h"
#include "canopencommanddeck.h"
#include "canopenpdoeditorpanel.h"
#include "canopenrpdopanel.h"
#include "canopensdopanel.h"
#include "canopentpdotypes.h"
#include "canopenwavebinding.h"
#include "canframe.h"
#include "canpanel.h"
#include "project/projectcontext.h"
#include "wavepanel.h"

#include <QComboBox>
#include <QFormLayout>
#include <QGroupBox>
#include <QHBoxLayout>
#include <QHeaderView>
#include <QLabel>
#include <QPushButton>
#include <QSpinBox>
#include <QTabWidget>
#include <QTableWidget>
#include <QTimer>
#include <QVariant>
#include <QVBoxLayout>

Q_DECLARE_METATYPE(CanopenClient::PdoField)

namespace
{
using State = CanopenClient::NodeState;
using Command = CanopenClient::NmtCommand;
enum TpdoColumn { NumberColumn, CobIdColumn, ObjectColumn, WidthColumn, TypeColumn, ValueColumn, HexColumn, FramesColumn,
                  TpdoColumnCount };

class CanopenNodeIdBox final : public QSpinBox
{
public:
    explicit CanopenNodeIdBox(QWidget *parent) : QSpinBox(parent)
    {
        setRange(0x01, 0x7F);
        setDisplayIntegerBase(16);
        setPrefix(QStringLiteral("0x"));
        setValue(0x10);
        setKeyboardTracking(false);
    }

protected:
    QString textFromValue(int value) const override
    {
        return formatCanopenNodeId(quint8(value)).mid(2);
    }
};

QString nodeStateText(State state)
{
    switch (state)
    {
    case State::Disconnected: return QObject::tr("请在 CAN 配置中连接");
    case State::Waiting: return QObject::tr("等待心跳");
    case State::BootUp: return QObject::tr("收到启动报文，等待心跳");
    case State::PreOperational: return QObject::tr("在线 · 预运行");
    case State::Operational: return QObject::tr("在线 · 运行");
    case State::Stopped: return QObject::tr("在线 · 停止");
    case State::TimedOut: return QObject::tr("心跳超时");
    }
    return {};
}

QString emergencyDescription(quint16 code)
{
    switch (code)
    {
    case 0x0000: return QObject::tr("故障复位或无故障");
    case 0x8110: return QObject::tr("CAN 接收溢出");
    case 0x8120: return QObject::tr("CAN 进入错误被动状态");
    case 0x8130: return QObject::tr("节点保护或心跳错误");
    case 0x8140: return QObject::tr("CAN 总线关闭后恢复");
    case 0x8150: return QObject::tr("CAN-ID 冲突");
    case 0x8210: return QObject::tr("PDO 长度错误");
    case 0x8220: return QObject::tr("PDO 超出长度");
    case 0x8240: return QObject::tr("SYNC 长度错误");
    case 0x8250: return QObject::tr("RPDO 超时");
    }
    switch (code & 0xF000)
    {
    case 0x1000: return QObject::tr("通用错误");
    case 0x2000: return QObject::tr("电流错误");
    case 0x3000: return QObject::tr("电压错误");
    case 0x4000: return QObject::tr("温度错误");
    case 0x5000: return QObject::tr("硬件错误");
    case 0x6000: return QObject::tr("软件错误");
    case 0x8000: return QObject::tr("监控或通信错误");
    case 0x9000: return QObject::tr("外部错误");
    default: return QObject::tr("请查阅设备错误码表");
    }
}
}

CanopenConsole::CanopenConsole(CanPanel *bus, WavePanel *wave, ProjectContext *project, QWidget *parent)
    : QWidget(parent)
{
    setObjectName("canopenConsolePage");
    auto *layout = new QVBoxLayout(this);
    layout->setContentsMargins(0, 0, 0, 0);
    auto *client = new CanopenClient([bus](quint16 id, const QByteArray &payload)
    {
        return bus->writeClassicFrame(id, payload);
    }, this);
    auto *nodeBox = new QGroupBox(tr("节点诊断"), this);
    auto *form = new QFormLayout(nodeBox);
    auto *nodeId = new CanopenNodeIdBox(nodeBox);
    nodeId->setObjectName("canopenTargetNode");
    nodeId->setToolTip(tr("十六进制节点 ID，有效范围为 0x01～0x7F"));
    form->addRow(tr("节点 ID"), nodeId);
    auto *state = new QLabel(nodeBox);
    state->setObjectName("canopenNodeState");
    state->setWordWrap(true);
    form->addRow(tr("心跳"), state);
    layout->addWidget(nodeBox);

    auto *pages = new QTabWidget(this);
    pages->setDocumentMode(true);
    layout->addWidget(pages, 1);
    auto *networkPage = new QWidget(pages);
    auto *networkLayout = new QVBoxLayout(networkPage);
    auto *nodes = new QTableWidget(0, 3, networkPage);
    nodes->setObjectName("canopenNodes");
    nodes->setHorizontalHeaderLabels({tr("节点 ID"), tr("状态"), tr("最近心跳")});
    nodes->setEditTriggers(QAbstractItemView::NoEditTriggers);
    nodes->setSelectionBehavior(QAbstractItemView::SelectRows);
    nodes->setSelectionMode(QAbstractItemView::SingleSelection);
    nodes->verticalHeader()->hide();
    nodes->horizontalHeader()->setSectionResizeMode(0, QHeaderView::ResizeToContents);
    nodes->horizontalHeader()->setSectionResizeMode(1, QHeaderView::Stretch);
    nodes->horizontalHeader()->setSectionResizeMode(2, QHeaderView::ResizeToContents);
    networkLayout->addWidget(nodes, 1);
    auto *nmt = new QComboBox(networkPage);
    nmt->addItem(tr("启动节点"), int(Command::Start));
    nmt->addItem(tr("停止节点"), int(Command::Stop));
    nmt->addItem(tr("进入预运行"), int(Command::PreOperational));
    nmt->addItem(tr("复位节点"), int(Command::ResetNode));
    nmt->addItem(tr("复位通信"), int(Command::ResetCommunication));
    nmt->setAccessibleName(tr("NMT 命令"));
    auto *nmtSend = new QPushButton(tr("发送 NMT"), networkPage);
    nmtSend->setObjectName("canopenSendNmt");
    auto *nmtRow = new QHBoxLayout;
    nmtRow->addWidget(nmt, 1);
    nmtRow->addWidget(nmtSend);
    networkLayout->addLayout(nmtRow);
    auto *nmtStatus = new QLabel(networkPage);
    nmtStatus->setWordWrap(true);
    nmtStatus->setObjectName("canopenNmtStatus");
    networkLayout->addWidget(nmtStatus);
    pages->addTab(networkPage, tr("网络"));

    auto *sdoPage = new CanopenSdoPanel(client, quint8(nodeId->value()), pages);
    pages->addTab(sdoPage, tr("对象字典"));

    // 快捷指令页：按钮全部由工程配置的 commands 生成，换工程即换一套按钮。
    // 复用对象字典页的字典来解析 valueText（判断字节数和类型），
    // 因此字典里导入过 EDS 时，这里可以直接写 "150" 而不必手拼字节。
    auto *commandDeck = new CanopenCommandDeck(client, sdoPage, project, pages);
    commandDeck->setObjectName("canopenCommandDeck");
    pages->addTab(commandDeck, tr("快捷指令"));

    auto *pdoBox = new QWidget(pages);
    auto *pdoLayout = new QVBoxLayout(pdoBox);
    auto *tpdoNumber = new QSpinBox(pdoBox);
    tpdoNumber->setRange(0, CanopenClient::maxPdoNumber);
    tpdoNumber->setSpecialValueText(tr("全部 TPDO"));
    tpdoNumber->setPrefix(tr("TPDO "));
    tpdoNumber->setAccessibleName(tr("读取映射的 TPDO 编号"));
    tpdoNumber->setObjectName("canopenTpdoNumber");
    auto *scan = new QPushButton(tr("读取映射"), pdoBox);
    scan->setObjectName("canopenReadPdo");
    auto *tpdoReadRow = new QHBoxLayout;
    tpdoReadRow->addWidget(tpdoNumber);
    tpdoReadRow->addWidget(scan);
    tpdoReadRow->addStretch();
    pdoLayout->addLayout(tpdoReadRow);
    auto *tpdoStatus = new QLabel(tr("等待读取映射"), pdoBox);
    tpdoStatus->setWordWrap(true);
    pdoLayout->addWidget(tpdoStatus);
    auto *tpdoTypes = new CanopenTpdoTypes(sdoPage, pdoBox);
    auto *waveBinding = new CanopenWaveBinding(client, tpdoTypes, wave, quint8(nodeId->value()), pdoBox);
    connect(waveBinding, &CanopenWaveBinding::sampleReceived, this, &CanopenConsole::sampleReceived);
    connect(waveBinding, &CanopenWaveBinding::sourcesReset, this, &CanopenConsole::sampleSourcesReset);
    pdoLayout->addWidget(waveBinding);
    auto *typeRow = new QHBoxLayout;
    auto *typeLabel = new QLabel(tr("字段类型"), pdoBox);
    auto *typeSelector = new QComboBox(pdoBox);
    typeSelector->setObjectName("canopenTpdoFieldType");
    typeLabel->setBuddy(typeSelector);
    typeRow->addWidget(typeLabel);
    typeRow->addWidget(typeSelector, 1);
    pdoLayout->addLayout(typeRow);
    auto *table = new QTableWidget(0, TpdoColumnCount, pdoBox);
    table->setObjectName("canopenPdoTable");
    table->setHorizontalHeaderLabels({tr("PDO"), tr("COB-ID"), tr("对象"), tr("位宽"), tr("类型"), tr("解析值"),
                                      tr("HEX"), tr("帧数")});
    table->setEditTriggers(QAbstractItemView::NoEditTriggers);
    table->setSelectionBehavior(QAbstractItemView::SelectRows);
    table->setSelectionMode(QAbstractItemView::SingleSelection);
    table->setAlternatingRowColors(true);
    table->verticalHeader()->hide();
    table->horizontalHeader()->setSectionResizeMode(QHeaderView::ResizeToContents);
    table->horizontalHeader()->setStretchLastSection(true);
    pdoLayout->addWidget(table, 1);
    const auto selectedField = [table]() -> std::optional<CanopenClient::PdoField>
    {
        if (const auto *item = table->item(table->currentRow(), ObjectColumn))
        {
            const auto data = item->data(Qt::UserRole);
            if (data.isValid())
                return data.value<CanopenClient::PdoField>();
        }
        return std::nullopt;
    };
    const auto refreshTypeSelector = [=]
    {
        typeSelector->clear();
        const auto field = selectedField();
        typeSelector->setPlaceholderText(tr("先选中一个 TPDO 字段"));
        const bool recording = wave->isRecording();
        typeSelector->setToolTip(recording ? tr("停止记录后可修改 TPDO 字段类型") : QString{});
        typeSelector->setEnabled(false);
        if (!field)
            return;
        typeSelector->addItem(tr("自动（对象字典）"), 0);
        CanopenObject object;
        for (const auto type : CanopenObject::pdoDataTypes(field->bits))
        {
            object.dataType = type;
            typeSelector->addItem(object.typeName(), int(type));
        }
        typeSelector->setCurrentIndex(typeSelector->findData(int(tpdoTypes->manualType(*field))));
        typeSelector->setEnabled(!recording && typeSelector->count() > 1);
    };
    connect(table, &QTableWidget::currentCellChanged, this, refreshTypeSelector);
    connect(wave, &WavePanel::sessionChanged, this, refreshTypeSelector);
    connect(tpdoTypes, &CanopenTpdoTypes::changed, this, refreshTypeSelector);
    connect(typeSelector, &QComboBox::activated, this, [=](int index)
    {
        if (const auto field = selectedField(); field && !wave->isRecording())
            tpdoTypes->setManualType(*field, quint16(typeSelector->itemData(index).toUInt()));
    });
    pages->addTab(pdoBox, tr("TPDO"));
    auto *rpdoPage = new CanopenRpdoPanel(client, sdoPage, pages);
    pages->addTab(rpdoPage, tr("RPDO / SYNC"));
    auto *editorPage = new CanopenPdoEditorPanel(client, pages);
    pages->addTab(editorPage, tr("PDO 配置"));

    auto *emcyPage = new QWidget(pages);
    auto *emcyLayout = new QVBoxLayout(emcyPage);
    auto *emergencies = new QTableWidget(0, 5, emcyPage);
    emergencies->setObjectName("canopenEmcyHistory");
    emergencies->setHorizontalHeaderLabels({tr("时间"), tr("节点"), tr("错误码"), tr("寄存器"), tr("厂家数据")});
    emergencies->setEditTriggers(QAbstractItemView::NoEditTriggers);
    emergencies->setSelectionBehavior(QAbstractItemView::SelectRows);
    emergencies->verticalHeader()->hide();
    emergencies->horizontalHeader()->setSectionResizeMode(QHeaderView::ResizeToContents);
    emcyLayout->addWidget(emergencies, 1);
    auto *emcyDetails = new QLabel(emcyPage);
    emcyDetails->setWordWrap(true);
    emcyLayout->addWidget(emcyDetails);
    auto *clearEmcy = new QPushButton(tr("清空历史"), emcyPage);
    clearEmcy->setEnabled(false);
    emcyLayout->addWidget(clearEmcy, 0, Qt::AlignLeft);
    pages->addTab(emcyPage, tr("EMCY"));

    const auto updateControls = [=]
    {
        const bool ready = client->canReadSdo();
        sdoPage->refreshControls();
        rpdoPage->refreshControls();
        editorPage->refreshControls();
        scan->setEnabled(ready);
        tpdoNumber->setEnabled(ready);
        nmtSend->setEnabled(ready);
        nodeId->setEnabled(client->canSelectNode());
        nodes->setEnabled(client->canSelectNode());
    };
    connect(sdoPage, &CanopenSdoPanel::operationChanged, this, updateControls);
    connect(client, &CanopenClient::rpdoMappingsChanged, this, updateControls);
    connect(client, &CanopenClient::pdoConfigurationChanged, this, updateControls);
    const auto updateNodes = [=]
    {
        const auto &discovered = client->nodes();
        if (nodes->rowCount() != discovered.size())
            nodes->setRowCount(discovered.size());
        int row = 0;
        for (auto it = discovered.constBegin(); it != discovered.constEnd(); ++it, ++row)
        {
            const auto &node = it.value();
            const QStringList values{formatCanopenNodeId(it.key()), nodeStateText(node.state),
                                     node.lastHeartbeat.time().toString(QStringLiteral("HH:mm:ss.zzz"))};
            for (int column = 0; column < values.size(); ++column)
            {
                auto *item = nodes->item(row, column);
                if (!item)
                    nodes->setItem(row, column, new QTableWidgetItem(values[column]));
                else if (item->text() != values[column])
                    item->setText(values[column]);
            }
            auto *idCell = nodes->item(row, 0);
            if (idCell->data(Qt::UserRole).toUInt() != it.key())
                idCell->setData(Qt::UserRole, uint(it.key()));
            if (it.key() == nodeId->value() && nodes->currentRow() != row)
                nodes->selectRow(row);
        }
    };
    connect(nodes, &QTableWidget::cellClicked, this, [=](int row, int)
    {
        if (const auto *item = nodes->item(row, 0))
            nodeId->setValue(item->data(Qt::UserRole).toInt());
    });
    connect(nodeId, &QSpinBox::valueChanged, this, [=](int node)
    {
        if ((client->nodeState() == State::Disconnected && client->canSelectNode()) || client->selectNode(quint8(node)))
        {
            sdoPage->setTargetNode(quint8(node));
            waveBinding->setTargetNode(quint8(node));
            nmtStatus->clear();
            nodes->clearSelection();
            updateNodes();
        }
        updateControls();
    });
    connect(nmtSend, &QPushButton::clicked, this, [=]
    {
        const auto error = client->sendNmt(Command(nmt->currentData().toInt()));
        if (!error.isEmpty())
            nmtStatus->setText(tr("发送失败：%1").arg(error));
    });
    connect(client, &CanopenClient::nmtFeedback, this, [=](const QString &message)
    {
        nmtStatus->setText(message);
        updateControls();
    });
    connect(client, &CanopenClient::emergencyReceived, this, [=]
    {
        if (emergencies->rowCount() >= client->emergencies().size())
            emergencies->removeRow(0);
        const auto &event = client->emergencies().constLast();
        const int row = emergencies->rowCount();
        emergencies->insertRow(row);
        const QStringList values{event.receivedAt.time().toString(QStringLiteral("HH:mm:ss.zzz")),
                                 formatCanopenNodeId(event.nodeId), formatCanHexValue(event.code, 4),
                                 formatCanHexValue(event.errorRegister, 2),
                                 QString::fromLatin1(event.manufacturerData.toHex(' ').toUpper())};
        const auto description = emergencyDescription(event.code);
        for (int i = 0; i < values.size(); ++i)
        {
            auto *item = new QTableWidgetItem(values[i]);
            item->setToolTip(description);
            emergencies->setItem(row, i, item);
        }
        if (!emergencies->currentItem())
        {
            emcyDetails->setText(tr("%1 · %2").arg(values[2], description));
            emergencies->scrollToBottom();
        }
        clearEmcy->setEnabled(true);
    });
    connect(emergencies, &QTableWidget::cellClicked, this, [=](int row, int)
    {
        const auto *code = emergencies->item(row, 2);
        emcyDetails->setText(tr("%1 · %2").arg(code->text(), code->toolTip()));
    });
    connect(clearEmcy, &QPushButton::clicked, client, &CanopenClient::clearEmergencies);
    connect(client, &CanopenClient::emergenciesCleared, this, [=]
    {
        emergencies->setRowCount(0);
        emcyDetails->clear();
        clearEmcy->setEnabled(false);
    });
    const auto updatePdoValues = [=]
    {
        if (client->readingPdoMappings())
            return;
        int row = 0;
        for (const auto &pdo : client->pdos())
        {
            if (pdo.fields.isEmpty())
            {
                ++row;
                continue;
            }
            const auto frameCount = QString::number(pdo.frameCount);
            for (const auto &field : pdo.fields)
            {
                const auto object = tpdoTypes->object(field);
                const auto raw = pdo.payload.isEmpty() ? quint64(0) : pdo.rawValue(field);
                const auto decoded = pdo.payload.isEmpty() ? QString{} : object.formatValue(raw, field.bits);
                const auto hex = pdo.payload.isEmpty() ? QStringLiteral("—")
                    : QString::number(raw, 16).rightJustified((field.bits + 3) / 4, QLatin1Char('0')).toUpper();
                auto *typeItem = table->item(row, TypeColumn);
                auto *typedItem = table->item(row, ValueColumn);
                auto *rawItem = table->item(row, HexColumn);
                auto *countItem = table->item(row++, FramesColumn);
                const auto type = object.typeName();
                const auto typeText = type.isEmpty() ? QStringLiteral("—") : type;
                if (typeItem->text() != typeText)
                    typeItem->setText(typeText);
                QString typeHint;
                if (type.isEmpty())
                    typeHint = tr("可选中字段手动设置类型");
                else if (tpdoTypes->manualType(field))
                    typeHint = tr("手动设置");
                else if (object.numericValue(0, field.bits))
                    typeHint = tr("对象字典");
                else
                    typeHint = tr("字典类型无法解析 %1 位字段").arg(field.bits);
                if (typeItem->toolTip() != typeHint)
                    typeItem->setToolTip(typeHint);
                const auto value = decoded.isEmpty() ? QStringLiteral("—") : decoded;
                if (typedItem->text() != value)
                    typedItem->setText(value);
                if (typedItem->toolTip() != object.name)
                    typedItem->setToolTip(object.name);
                if (rawItem->text() != hex)
                    rawItem->setText(hex);
                if (countItem->text() != frameCount)
                    countItem->setText(frameCount);
            }
        }
    };
    connect(tpdoTypes, &CanopenTpdoTypes::changed, this, updatePdoValues);
    connect(client, &CanopenClient::pdoMappingsChanged, this, [=]
    {
        table->clearSpans();
        table->setRowCount(0);
        int readable = 0;
        if (!client->readingPdoMappings())
        {
            const auto &pdos = client->pdos();
            for (auto it = pdos.cbegin(); it != pdos.cend(); ++it)
            {
                const auto &pdo = it.value();
                const auto number = QString::number(it.key() + 1);
                if (pdo.fields.isEmpty())
                {
                    const int row = table->rowCount();
                    table->insertRow(row);
                    table->setItem(row, NumberColumn, new QTableWidgetItem(number));
                    table->setSpan(row, CobIdColumn, 1, table->columnCount() - 1);
                    table->setItem(row, CobIdColumn, new QTableWidgetItem(pdo.status));
                    continue;
                }
                ++readable;
                for (const auto &field : pdo.fields)
                {
                    const int row = table->rowCount();
                    table->insertRow(row);
                    const QStringList cells{number, formatStandardCanId(pdo.cobId),
                                            canopenObjectAddress(field.index, field.subindex),
                                            QString::number(field.bits), QStringLiteral("—"), QStringLiteral("—"),
                                            QStringLiteral("—"), QStringLiteral("0")};
                    for (int column = 0; column < cells.size(); ++column)
                        table->setItem(row, column, new QTableWidgetItem(cells[column]));
                    table->item(row, CobIdColumn)->setToolTip(pdo.parametersText());
                    table->item(row, ObjectColumn)->setData(Qt::UserRole, QVariant::fromValue(field));
                }
            }
        }
        if (client->readingPdoMappings())
            tpdoStatus->setText(tr("正在读取 TPDO 映射…"));
        else if (!client->pdoReadError().isEmpty())
            tpdoStatus->setText(tr("读取中断，已载入 %1 个 TPDO · %2").arg(readable).arg(client->pdoReadError()));
        else if (client->pdos().isEmpty())
            tpdoStatus->setText(tr("暂无 TPDO 映射"));
        else
            tpdoStatus->setText(tr("已载入 %1 个 TPDO").arg(readable));
        updateControls();
        refreshTypeSelector();
        updatePdoValues();
    });
    auto *pdoRefresh = new QTimer(this);
    pdoRefresh->setInterval(150);
    connect(pdoRefresh, &QTimer::timeout, this, updatePdoValues);
    connect(pdoRefresh, &QTimer::timeout, this, updateNodes);
    connect(scan, &QPushButton::clicked, this, [=] { client->readPdoMappings(tpdoNumber->value()); });

    state->setText(tr("请在 CAN 配置中连接"));
    updateControls();
    refreshTypeSelector();
    updatePdoValues();
    connect(bus, &CanPanel::frameReceived, client, &CanopenClient::receiveFrame);
    connect(bus, &CanPanel::connectionChanged, this, [=](bool connected)
    {
        if (connected)
        {
            if (client->start(quint8(nodeId->value())))
                pdoRefresh->start();
            else
                state->setText(tr("CANopen 初始化失败"));
        }
        else
        {
            pdoRefresh->stop();
            client->stop();
            sdoPage->clearImportedDictionaries();
            state->setText(tr("请在 CAN 配置中连接"));
            nmtStatus->clear();
            updateNodes();
        }
        updateControls();
        emit connectionChanged(connected);
    });
    connect(client, &CanopenClient::nodeStateChanged, this, [=](CanopenClient::NodeState status)
    {
        state->setText(nodeStateText(status));
        updateControls();
    });
}
