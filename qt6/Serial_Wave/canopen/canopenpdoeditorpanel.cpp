#include "canopenpdoeditorpanel.h"
#include "canframe.h"
#include "canopenobjectdictionary.h"

#include <QCheckBox>
#include <QComboBox>
#include <QFormLayout>
#include <QLabel>
#include <QPlainTextEdit>
#include <QPushButton>
#include <QRegularExpression>
#include <QScrollArea>
#include <QSpinBox>
#include <QVBoxLayout>

namespace
{
constexpr quint32 disabledBit = 0x80000000U;
using Configuration = CanopenClient::PdoConfiguration;

QStringList fieldLines(const Configuration &configuration)
{
    QStringList lines;
    for (quint32 entry : configuration.mapping)
        lines.append(QStringLiteral("%1 %2").arg(canopenObjectAddress(quint16(entry >> 16), quint8(entry >> 8)))
                         .arg(quint8(entry)));
    return lines;
}

QString describe(const Configuration &configuration)
{
    const auto cobId = *configuration.cobId;
    return QObject::tr("%1 · %2 · 类型 %3 · 定时器 %4 · 映射 [%5]")
        .arg(formatStandardCanId(cobId & maxStandardCanId),
             (cobId & disabledBit) ? QObject::tr("禁用") : QObject::tr("启用"),
             configuration.transmissionType ? QString::number(*configuration.transmissionType) : QStringLiteral("—"),
             configuration.eventTimerMs ? QObject::tr("%1 ms").arg(*configuration.eventTimerMs) : QStringLiteral("—"),
             fieldLines(configuration).join(QStringLiteral(", ")));
}
}

CanopenPdoEditorPanel::CanopenPdoEditorPanel(CanopenClient *client, QWidget *parent) : QWidget(parent), m_client(client)
{
    auto *layout = new QVBoxLayout(this);
    layout->setContentsMargins(0, 0, 0, 0);
    auto *scroll = new QScrollArea(this);
    scroll->setFrameShape(QFrame::NoFrame);
    scroll->setWidgetResizable(true);
    auto *body = new QWidget(scroll);
    auto *content = new QVBoxLayout(body);
    scroll->setWidget(body);
    layout->addWidget(scroll);

    auto *pick = new QHBoxLayout;
    m_pdo = new QComboBox(body);
    m_pdo->setObjectName("canopenEditPdoSelection");
    m_pdo->setAccessibleName(tr("配置目标 PDO"));
    for (const auto *prefix : {"TPDO", "RPDO"})
        for (int i = 1; i <= 4; ++i)
            m_pdo->addItem(QStringLiteral("%1 %2").arg(QString::fromLatin1(prefix)).arg(i));
    pick->addWidget(m_pdo, 1);
    m_load = new QPushButton(tr("读取配置"), body);
    m_load->setObjectName("canopenLoadPdoConfiguration");
    pick->addWidget(m_load);
    content->addLayout(pick);
    m_original = new QLabel(body);
    m_original->setWordWrap(true);
    m_original->setTextInteractionFlags(Qt::TextSelectableByMouse);
    content->addWidget(m_original);

    auto *form = new QFormLayout;
    m_cobId = new QSpinBox(body);
    m_cobId->setRange(0, maxStandardCanId);
    m_cobId->setDisplayIntegerBase(16);
    m_cobId->setPrefix(QStringLiteral("0x"));
    form->addRow(tr("COB-ID"), m_cobId);
    m_enabled = new QCheckBox(tr("启用 PDO"), body);
    form->addRow(m_enabled);
    m_type = new QSpinBox(body);
    m_type->setRange(0, 255);
    form->addRow(tr("传输类型"), m_type);
    m_timer = new QSpinBox(body);
    m_timer->setRange(0, 65535);
    m_timer->setSuffix(QStringLiteral(" ms"));
    form->addRow(tr("事件定时器"), m_timer);
    content->addLayout(form);
    m_mapping = new QPlainTextEdit(body);
    m_mapping->setObjectName("canopenPdoDraftMapping");
    m_mapping->setAccessibleName(tr("每行一个映射条目"));
    m_mapping->setPlaceholderText(tr("每行填写 0x索引:子索引 位宽，例如 0x2001:01 16"));
    m_mapping->setFixedHeight(100);
    content->addWidget(m_mapping);

    m_preview = new QLabel(body);
    m_preview->setWordWrap(true);
    m_preview->setTextInteractionFlags(Qt::TextSelectableByMouse);
    content->addWidget(m_preview);
    m_apply = new QPushButton(tr("应用并读回"), body);
    m_apply->setObjectName("canopenApplyPdoConfiguration");
    content->addWidget(m_apply, 0, Qt::AlignLeft);
    m_status = new QLabel(body);
    m_status->setObjectName("canopenPdoConfigurationStatus");
    m_status->setWordWrap(true);
    content->addWidget(m_status);
    content->addStretch();

    connect(m_pdo, &QComboBox::currentIndexChanged, this, [this]
    {
        m_loadedSelection = -1;
        m_populated = false;
        m_original->clear();
        m_mapping->clear();
        m_status->clear();
        refreshControls();
    });
    connect(m_load, &QPushButton::clicked, this, [this]
    {
        m_loadedSelection = m_pdo->currentIndex();
        m_populated = false;
        if (!m_client->readPdoConfiguration(m_loadedSelection >= 4, m_loadedSelection % 4))
            m_status->setText(tr("无法读取 PDO 配置"));
    });
    connect(m_apply, &QPushButton::clicked, this, [this]
    {
        if (const auto desired = draft())
        {
            const auto error = m_client->applyPdoConfiguration(*desired);
            if (!error.isEmpty())
                m_status->setText(error);
        }
    });
    connect(m_cobId, &QSpinBox::valueChanged, this, &CanopenPdoEditorPanel::refreshControls);
    connect(m_enabled, &QCheckBox::toggled, this, &CanopenPdoEditorPanel::refreshControls);
    connect(m_type, &QSpinBox::valueChanged, this, &CanopenPdoEditorPanel::refreshControls);
    connect(m_timer, &QSpinBox::valueChanged, this, &CanopenPdoEditorPanel::refreshControls);
    connect(m_mapping, &QPlainTextEdit::textChanged, this, &CanopenPdoEditorPanel::refreshControls);
    connect(m_client, &CanopenClient::pdoConfigurationChanged, this, &CanopenPdoEditorPanel::updateConfiguration);
    refreshControls();
}

std::optional<Configuration> CanopenPdoEditorPanel::draft() const
{
    if (m_loadedSelection != m_pdo->currentIndex() || !m_client->originalPdoConfiguration() || !m_populated)
        return std::nullopt;
    Configuration configuration = *m_client->originalPdoConfiguration();
    // Keep the device's RTR flag. The editor handles standard CAN IDs and validity.
    configuration.cobId = (*configuration.cobId & 0x40000000U) | quint32(m_cobId->value()) |
                          (m_enabled->isChecked() ? 0U : disabledBit);
    if (configuration.transmissionType)
        configuration.transmissionType = quint8(m_type->value());
    if (configuration.eventTimerMs)
        configuration.eventTimerMs = quint16(m_timer->value());
    configuration.mapping.clear();
    static const QRegularExpression entry(QStringLiteral(R"(^(?:0x)?([0-9a-f]{4}):([0-9a-f]{2})\s+([0-9]{1,2})$)"),
                                          QRegularExpression::CaseInsensitiveOption);
    int length = 0;
    for (const auto &raw : m_mapping->toPlainText().split(QLatin1Char('\n')))
    {
        const auto line = raw.trimmed();
        if (line.isEmpty())
            continue;
        const auto match = entry.match(line);
        const auto bits = match.captured(3).toUInt();
        length += int(bits);
        if (!match.hasMatch() || bits == 0 || length > 64)
            return std::nullopt;
        const auto index = match.captured(1).toUInt(nullptr, 16);
        const auto subindex = match.captured(2).toUInt(nullptr, 16);
        configuration.mapping.append((index << 16) | (subindex << 8) | bits);
    }
    return configuration;
}

void CanopenPdoEditorPanel::refreshControls()
{
    const bool ready = m_client->canReadSdo();
    const auto &original = m_client->originalPdoConfiguration();
    const bool editable = ready && original && m_populated && m_loadedSelection == m_pdo->currentIndex();
    m_pdo->setEnabled(m_client->canSelectNode());
    m_load->setEnabled(ready);
    m_cobId->setEnabled(editable);
    m_enabled->setEnabled(editable);
    m_type->setEnabled(editable && original->transmissionType.has_value());
    m_timer->setEnabled(editable && original->eventTimerMs.has_value());
    m_mapping->setEnabled(editable);
    const auto desired = draft();
    m_apply->setEnabled(desired && original && !(*desired == *original) && m_client->canApplyPdoConfiguration());
    m_preview->setText(desired ? tr("目标 · %1").arg(describe(*desired))
        : editable ? tr("请核对映射格式和位宽，总长度最多 64 位") : QString{});
    m_apply->setToolTip(tr("读取原配置后，在预运行状态应用修改"));
}

void CanopenPdoEditorPanel::updateConfiguration()
{
    const auto &original = m_client->originalPdoConfiguration();
    if (m_loadedSelection == m_pdo->currentIndex())
    {
        if (!original)
        {
            m_populated = false;
            m_original->clear();
        }
        else if (!m_populated)
        {
            m_cobId->setValue(*original->cobId & maxStandardCanId);
            m_enabled->setChecked((*original->cobId & disabledBit) == 0);
            m_type->setValue(original->transmissionType.value_or(0));
            m_timer->setValue(original->eventTimerMs.value_or(0));
            m_mapping->setPlainText(fieldLines(*original).join(QLatin1Char('\n')));
            m_populated = true;
        }
        QStringList snapshots;
        if (original)
            snapshots.append(tr("原配置 · %1").arg(describe(*original)));
        if (const auto &observed = m_client->observedPdoConfiguration();
            observed && (!original || !(*original == *observed) || !m_client->pdoObservationComplete()))
        {
            const auto title = m_client->pdoObservationComplete() ? tr("设备读回") : tr("设备读回（部分）");
            snapshots.append(QStringLiteral("%1 · %2").arg(title, describe(*observed)));
        }
        m_original->setText(snapshots.join(QLatin1Char('\n')));
        m_status->setText(m_client->pdoConfigurationStatus());
    }
    refreshControls();
}
