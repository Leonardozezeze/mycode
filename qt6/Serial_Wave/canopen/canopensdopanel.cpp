#include "canopensdopanel.h"
#include "canopenclient.h"
#include "canframe.h"

#include <QFile>
#include <QFileDialog>
#include <QFormLayout>
#include <QHeaderView>
#include <QLabel>
#include <QLineEdit>
#include <QPushButton>
#include <QRegularExpression>
#include <QSpinBox>
#include <QTreeWidget>
#include <QVBoxLayout>

CanopenSdoPanel::CanopenSdoPanel(CanopenClient *client, quint8 node, QWidget *parent)
    : QWidget(parent), m_client(client), m_node(node)
{
    auto *layout = new QVBoxLayout(this);
    auto *searchRow = new QHBoxLayout;
    m_search = new QLineEdit(this);
    m_search->setObjectName("canopenObjectSearch");
    m_search->setPlaceholderText(tr("搜索索引、子索引或名称"));
    m_search->setClearButtonEnabled(true);
    searchRow->addWidget(m_search, 1);
    auto *import = new QPushButton(tr("导入 EDS…"), this);
    import->setObjectName("canopenImportEds");
    searchRow->addWidget(import);
    layout->addLayout(searchRow);
    m_tree = new QTreeWidget(this);
    m_tree->setObjectName("canopenObjectTree");
    m_tree->setHeaderLabels({tr("索引"), tr("名称"), tr("类型"), tr("权限")});
    m_tree->setAlternatingRowColors(true);
    m_tree->setUniformRowHeights(true);
    m_tree->header()->setSectionResizeMode(0, QHeaderView::ResizeToContents);
    m_tree->header()->setSectionResizeMode(1, QHeaderView::Stretch);
    m_tree->header()->setSectionResizeMode(2, QHeaderView::ResizeToContents);
    m_tree->header()->setSectionResizeMode(3, QHeaderView::ResizeToContents);
    m_tree->header()->setStretchLastSection(false);
    layout->addWidget(m_tree, 1);

    auto *form = new QFormLayout;
    auto *address = new QHBoxLayout;
    m_index = new QSpinBox(this);
    m_index->setObjectName("canopenSdoIndex");
    m_index->setRange(0, 0xFFFF);
    m_index->setDisplayIntegerBase(16);
    m_index->setPrefix(QStringLiteral("0x"));
    m_index->setValue(0x1000);
    m_index->setAccessibleName(tr("对象索引"));
    address->addWidget(m_index);
    m_subindex = new QSpinBox(this);
    m_subindex->setObjectName("canopenSdoSubindex");
    m_subindex->setRange(0, 0xFF);
    m_subindex->setDisplayIntegerBase(16);
    m_subindex->setPrefix(QStringLiteral("0x"));
    m_subindex->setAccessibleName(tr("子索引"));
    address->addWidget(m_subindex);
    form->addRow(tr("索引／子索引"), address);
    m_input = new QLineEdit(this);
    m_input->setObjectName("canopenSdoWriteData");
    m_input->setPlaceholderText(tr("1～4 字节，例如 E8 03"));
    m_input->setToolTip(tr("按总线顺序填写 HEX 字节，多字节数值使用小端顺序。"));
    form->addRow(tr("写入 HEX"), m_input);
    layout->addLayout(form);

    auto *actions = new QHBoxLayout;
    m_read = new QPushButton(tr("读取 SDO"), this);
    m_read->setObjectName("canopenRead");
    actions->addWidget(m_read);
    m_write = new QPushButton(tr("写入 SDO"), this);
    m_write->setObjectName("canopenWrite");
    actions->addWidget(m_write);
    actions->addStretch();
    layout->addLayout(actions);
    m_result = new QLabel(this);
    m_result->setObjectName("canopenReadResult");
    m_result->setWordWrap(true);
    m_result->setTextFormat(Qt::PlainText);
    m_result->setTextInteractionFlags(Qt::TextSelectableByMouse);
    layout->addWidget(m_result);

    connect(m_search, &QLineEdit::textChanged, this, &CanopenSdoPanel::rebuildTree);
    connect(import, &QPushButton::clicked, this, &CanopenSdoPanel::importEds);
    connect(m_tree, &QTreeWidget::currentItemChanged, this, [this](QTreeWidgetItem *item)
    {
        if (!item || !m_client->canSelectNode() || !item->data(0, Qt::UserRole).isValid())
            return;
        const auto address = item->data(0, Qt::UserRole).toUInt();
        m_index->setValue(address >> 8);
        m_subindex->setValue(address & 0xFF);
    });
    const auto addressChanged = [this]
    {
        m_result->clear();
        m_input->clear();
        refreshControls();
    };
    connect(m_index, &QSpinBox::valueChanged, this, addressChanged);
    connect(m_subindex, &QSpinBox::valueChanged, this, addressChanged);
    connect(m_input, &QLineEdit::textChanged, this, &CanopenSdoPanel::refreshControls);
    connect(m_read, &QPushButton::clicked, this, [this]
    {
        m_result->setText(tr("正在读取…"));
        if (!m_client->readObject(quint16(m_index->value()), quint8(m_subindex->value())))
            m_result->setText(tr("无法发起读取"));
        emit operationChanged();
    });
    connect(m_write, &QPushButton::clicked, this, [this]
    {
        const auto value = writeValue();
        m_result->setText(tr("正在写入…"));
        if (!m_client->writeObject(quint16(m_index->value()), quint8(m_subindex->value()), value))
            m_result->setText(tr("无法发起写入"));
        emit operationChanged();
    });
    connect(m_client, &CanopenClient::readFinished, this, [this](const QByteArray &value, const QString &error)
    {
        if (!error.isEmpty())
            m_result->setText(error);
        else
        {
            quint64 bits = 0;
            for (qsizetype i = 0; i < value.size(); ++i)
                bits |= quint64(quint8(value[i])) << (i * 8);
            const auto *object = currentObject();
            const auto decoded = object ? object->formatValue(bits, int(value.size()) * 8) : QString{};
            const auto hex = QString::fromLatin1(value.toHex(' ').toUpper());
            m_result->setText(decoded.isEmpty() ? tr("读取成功 · HEX %1").arg(hex)
                                                : tr("读取成功 · %1 · HEX %2").arg(decoded, hex));
        }
        emit operationChanged();
    });
    connect(m_client, &CanopenClient::writeFinished, this, [this](const QString &error)
    {
        m_result->setText(error.isEmpty() ? tr("设备已确认写入，可再次读取核对") : error);
        emit operationChanged();
    });
    rebuildTree();
    refreshControls();
}

const CanopenObjectDictionary &CanopenSdoPanel::dictionary() const
{
    const auto it = m_imported.constFind(m_node);
    return it == m_imported.constEnd() ? m_standardDictionary : it.value();
}

void CanopenSdoPanel::setTargetNode(quint8 node)
{
    if (node == m_node)
        return;
    m_node = node;
    m_input->clear();
    m_result->clear();
    rebuildTree();
    refreshControls();
    emit dictionaryChanged();
}

void CanopenSdoPanel::clearImportedDictionaries()
{
    m_input->clear();
    if (m_imported.isEmpty())
        return;
    m_imported.clear();
    rebuildTree();
    refreshControls();
    emit dictionaryChanged();
}

const CanopenObject *CanopenSdoPanel::currentObject() const
{
    return dictionary().find(quint16(m_index->value()), quint8(m_subindex->value()));
}

QByteArray CanopenSdoPanel::writeValue() const
{
    static const QRegularExpression bytes(QStringLiteral(R"(^(?:[0-9A-Fa-f]{2}\s*){1,4}$)"));
    const auto text = m_input->text().trimmed();
    return bytes.match(text).hasMatch() ? QByteArray::fromHex(text.toLatin1()) : QByteArray{};
}

void CanopenSdoPanel::refreshControls()
{
    const bool ready = m_client->canReadSdo();
    const auto *object = currentObject();
    const auto value = writeValue();
    const int expectedBytes = object ? object->storageBytes() : 0;
    m_read->setEnabled(ready && (!object || object->readable()));
    m_write->setEnabled(ready && (!object || object->writable()) && !value.isEmpty() &&
                        (!expectedBytes || value.size() == expectedBytes));
    m_index->setEnabled(m_client->canSelectNode());
    m_subindex->setEnabled(m_client->canSelectNode());
    m_tree->setEnabled(m_client->canSelectNode());
    m_input->setEnabled(m_client->canSelectNode() && (!object || object->writable()));
    m_write->setToolTip(object && !object->writable() ? tr("该对象的字典权限不允许写入")
                         : expectedBytes ? tr("该类型需要 %1 字节").arg(expectedBytes) : QString{});
}

void CanopenSdoPanel::rebuildTree()
{
    m_tree->clear();
    auto filter = m_search->text().trimmed();
    if (filter.startsWith(QStringLiteral("0x"), Qt::CaseInsensitive))
        filter.remove(0, 2);
    quint16 previousIndex = 0;
    QTreeWidgetItem *group = nullptr;
    for (const auto &object : dictionary().entries())
    {
        const auto address = canopenObjectAddress(object.index, object.subindex);
        if (!address.contains(filter, Qt::CaseInsensitive) && !object.name.contains(filter, Qt::CaseInsensitive))
            continue;
        if (!group || previousIndex != object.index)
        {
            group = new QTreeWidgetItem(m_tree, {address.left(6)});
            previousIndex = object.index;
        }
        auto *row = new QTreeWidgetItem(group, {address.mid(7), object.name, object.typeName(), object.access});
        row->setData(0, Qt::UserRole, (quint32(object.index) << 8) | object.subindex);
        if (object.subindex == 0)
            group->setData(0, Qt::UserRole, row->data(0, Qt::UserRole));
        group->setExpanded(true);
    }
}

void CanopenSdoPanel::importEds()
{
    if (!m_client->canSelectNode())
        return;
    const auto path = QFileDialog::getOpenFileName(this, tr("为节点 %1 导入 EDS").arg(formatCanopenNodeId(m_node)), {},
                                                   tr("电子数据表 (*.eds)"));
    if (path.isEmpty())
        return;
    QFile file(path);
    if (!file.open(QIODevice::ReadOnly) || file.size() > 2 * 1024 * 1024)
    {
        m_result->setText(tr("无法读取 EDS，文件需小于 2 MB"));
        return;
    }
    CanopenObjectDictionary parsed;
    QString error;
    if (!parsed.loadEds(file.readAll(), error))
    {
        m_result->setText(error);
        return;
    }
    m_imported.insert(m_node, std::move(parsed));
    m_input->clear();
    rebuildTree();
    refreshControls();
    m_result->setText(tr("已为节点 %1 导入 EDS 描述").arg(formatCanopenNodeId(m_node)));
    emit dictionaryChanged();
}
