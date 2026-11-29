#include "canopenwavebinding.h"
#include "canframe.h"
#include "canopentpdotypes.h"
#include "wavepanel.h"

#include <QComboBox>
#include <QDialog>
#include <QDialogButtonBox>
#include <QDoubleSpinBox>
#include <QGridLayout>
#include <QLabel>
#include <QPushButton>
#include <algorithm>

namespace
{
constexpr std::array<const char *, waveformChannelCount> channelNames{
    QT_TRANSLATE_NOOP("CanopenWaveBinding", "破碎率（%）"),
    QT_TRANSLATE_NOOP("CanopenWaveBinding", "含杂率（%）"),
    QT_TRANSLATE_NOOP("CanopenWaveBinding", "实际转速（rpm）"),
    QT_TRANSLATE_NOOP("CanopenWaveBinding", "目标转速（rpm）"),
    QT_TRANSLATE_NOOP("CanopenWaveBinding", "推杆行程（%）")
};
constexpr std::array<double TelemetrySample::*, waveformChannelCount> channelValues{
    &TelemetrySample::crushRate, &TelemetrySample::impurityRate, &TelemetrySample::rpm,
    &TelemetrySample::targetRpm, &TelemetrySample::actuatorPosition
};
}

CanopenWaveBinding::CanopenWaveBinding(CanopenClient *client, CanopenTpdoTypes *types, WavePanel *wave,
                                     quint8 node, QWidget *parent)
    : QWidget(parent), m_client(client), m_types(types), m_wave(wave), m_node(node)
{
    auto *layout = new QHBoxLayout(this);
    layout->setContentsMargins(0, 0, 0, 0);
    m_edit = new QPushButton(tr("绑定波形…"), this);
    m_edit->setObjectName("canopenBindWave");
    layout->addWidget(m_edit);
    m_status = new QLabel(this);
    m_status->setWordWrap(true);
    layout->addWidget(m_status, 1);
    connect(m_edit, &QPushButton::clicked, this, &CanopenWaveBinding::editBindings);
    const auto refreshSources = [this]
    {
        emit sourcesReset();
        refresh();
    };
    connect(m_client, &CanopenClient::pdoMappingsChanged, this, refreshSources);
    connect(m_types, &CanopenTpdoTypes::changed, this, refreshSources);
    connect(m_client, &CanopenClient::tpdoReceived, this, &CanopenWaveBinding::receiveFrame);
    connect(m_wave, &WavePanel::sessionStarted, this, [this] { m_recordingNode = m_node; });
    connect(m_wave, &WavePanel::sessionChanged, this, &CanopenWaveBinding::refresh);
    refresh();
}

bool CanopenWaveBinding::Source::matchesField(const CanopenClient::PdoField &other) const
{
    return field.index == other.index && field.subindex == other.subindex &&
           field.bits == other.bits && field.offset == other.offset;
}

bool CanopenWaveBinding::Source::operator==(const Source &other) const
{
    return pdo == other.pdo && dataType == other.dataType && matchesField(other.field);
}

void CanopenWaveBinding::setTargetNode(quint8 node)
{
    m_node = node;
    refresh();
}

QList<CanopenWaveBinding::Source> CanopenWaveBinding::availableSources() const
{
    QList<Source> sources;
    if (m_client->readingPdoMappings())
        return sources;
    const auto &pdos = m_client->pdos();
    for (auto it = pdos.cbegin(); it != pdos.cend(); ++it)
    {
        for (const auto &field : it->fields)
        {
            const auto object = m_types->object(field);
            if (object.numericValue(0, field.bits))
                sources.append({it.key(), field, object.dataType});
        }
    }
    return sources;
}

void CanopenWaveBinding::refresh()
{
    const auto sources = availableSources();
    const auto bindings = m_bindings.value(m_node);
    int bound = 0;
    int available = 0;
    for (const auto &binding : bindings)
    {
        if (binding.source.pdo < 0)
            continue;
        ++bound;
        if (sources.contains(binding.source))
            ++available;
    }
    const bool recording = m_wave->isRecording();
    m_edit->setEnabled(!recording && (!sources.isEmpty() || bound > 0));
    if (recording && m_recordingNode != m_node)
        m_status->setText(tr("当前会话采集节点 %1").arg(formatCanopenNodeId(m_recordingNode)));
    else if (bound == 0)
        m_status->setText(sources.isEmpty() ? tr("请读取 TPDO 映射并确认字段类型") : tr("请选择要采集的字段"));
    else if (available < bound)
        m_status->setText(tr("%1/%2 路可采集 · 请检查映射和字段类型").arg(available).arg(bound));
    else
        m_status->setText(recording ? tr("记录中 · 已绑定 %1 路").arg(bound)
                                   : tr("已绑定 %1 路 · 状态实时更新").arg(bound));
}

void CanopenWaveBinding::editBindings()
{
    const auto node = m_node;
    auto bindings = m_bindings.value(node);
    const auto sources = availableSources();
    QStringList sourceLabels;
    for (const auto &source : sources)
    {
        const auto &field = source.field;
        const auto object = m_types->object(field);
        const auto label = object.name.isEmpty() ? object.typeName() : object.name;
        sourceLabels.append(tr("TPDO %1 · %2 · %3 · 位偏移 %4")
            .arg(source.pdo + 1).arg(canopenObjectAddress(field.index, field.subindex), label).arg(field.offset));
    }
    QDialog dialog(this);
    dialog.setObjectName("canopenWaveBindingDialog");
    dialog.setWindowTitle(tr("绑定节点 %1 的波形通道").arg(formatCanopenNodeId(node)));
    auto *layout = new QGridLayout(&dialog);
    layout->addWidget(new QLabel(tr("波形通道"), &dialog), 0, 0);
    layout->addWidget(new QLabel(tr("TPDO 字段"), &dialog), 0, 1);
    layout->addWidget(new QLabel(tr("倍率"), &dialog), 0, 2);
    layout->setColumnStretch(1, 1);

    std::array<QComboBox *, waveformChannelCount> choices{};
    std::array<QDoubleSpinBox *, waveformChannelCount> scales{};
    for (int channel = 0; channel < waveformChannelCount; ++channel)
    {
        const auto name = tr(channelNames[channel]);
        layout->addWidget(new QLabel(name, &dialog), channel + 1, 0);
        auto *choice = choices[channel] = new QComboBox(&dialog);
        choice->setObjectName(QStringLiteral("canopenWaveSource%1").arg(channel));
        choice->setAccessibleName(name);
        choice->setSizeAdjustPolicy(QComboBox::AdjustToMinimumContentsLengthWithIcon);
        choice->setMinimumContentsLength(30);
        choice->addItem(tr("未绑定"), -1);
        for (int i = 0; i < sourceLabels.size(); ++i)
        {
            choice->addItem(sourceLabels[i], i);
            choice->setItemData(choice->count() - 1, sourceLabels[i], Qt::ToolTipRole);
        }
        const auto &binding = bindings[channel];
        const int source = int(sources.indexOf(binding.source));
        if (source < 0 && binding.source.pdo >= 0)
        {
            choice->addItem(tr("保留原绑定（当前不可用）"), -2);
            choice->setCurrentIndex(choice->count() - 1);
        }
        else
            choice->setCurrentIndex(source + 1);
        layout->addWidget(choice, channel + 1, 1);

        auto *scale = scales[channel] = new QDoubleSpinBox(&dialog);
        scale->setAccessibleName(tr("%1倍率").arg(name));
        scale->setToolTip(tr("采集值乘以倍率后写入会话。例如比例 0.03 乘 100 得到 3%。"));
        scale->setRange(-1e9, 1e9);
        scale->setDecimals(6);
        scale->setValue(binding.source.pdo >= 0 ? binding.scale : (channel < 2 ? 100.0 : 1.0));
        const auto updateScale = [choice, scale]
        {
            scale->setEnabled(choice->currentData().toInt() != -1);
            choice->setToolTip(choice->currentText());
        };
        connect(choice, &QComboBox::currentIndexChanged, scale, updateScale);
        updateScale();
        layout->addWidget(scale, channel + 1, 2);
    }
    auto *buttons = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, &dialog);
    connect(buttons, &QDialogButtonBox::accepted, &dialog, &QDialog::accept);
    connect(buttons, &QDialogButtonBox::rejected, &dialog, &QDialog::reject);
    layout->addWidget(buttons, waveformChannelCount + 1, 0, 1, 3);
    if (dialog.exec() != QDialog::Accepted || m_wave->isRecording() || m_node != node)
        return;
    for (int channel = 0; channel < waveformChannelCount; ++channel)
    {
        const int choice = choices[channel]->currentData().toInt();
        auto &binding = bindings[channel];
        if (choice == -1)
            binding = {};
        else
        {
            if (choice >= 0)
                binding.source = sources[choice];
            binding.scale = scales[channel]->value();
        }
    }
    m_bindings.insert(node, bindings);
    emit sourcesReset();
    refresh();
}

void CanopenWaveBinding::receiveFrame(int offset)
{
    if (m_client->readingPdoMappings())
        return;
    const auto bindings = m_bindings.constFind(m_node);
    if (bindings == m_bindings.cend())
        return;
    const auto &pdos = m_client->pdos();
    const auto pdo = pdos.constFind(offset);
    if (pdo == pdos.cend())
        return;

    TelemetrySample sample;
    bool hasValue = false;
    for (int channel = 0; channel < waveformChannelCount; ++channel)
    {
        const auto &binding = bindings.value()[channel];
        const auto &source = binding.source;
        if (source.pdo != offset)
            continue;
        const auto field = std::find_if(pdo->fields.cbegin(), pdo->fields.cend(),
                                        [&source](const auto &f) { return source.matchesField(f); });
        if (field == pdo->fields.cend())
            continue;
        const auto object = m_types->object(*field);
        if (object.dataType != source.dataType)
            continue;
        const auto value = object.numericValue(pdo->rawValue(*field), field->bits);
        if (!value)
            continue;
        const double scaled = *value * binding.scale;
        if (!qIsFinite(scaled))
            continue;
        sample.*channelValues[channel] = scaled;
        hasValue = true;
    }
    if (!hasValue)
        return;
    emit sampleReceived(sample);
    if (m_wave->isRecording() && m_recordingNode == m_node)
    {
        sample.time = double(m_wave->sessionClock().nsecsElapsed()) / 1e9;
        m_wave->addSample(sample);
    }
}
