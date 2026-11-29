#include "statuspanel.h"

#include <QGridLayout>
#include <QVBoxLayout>
#include <QHBoxLayout>
#include <QLabel>
#include <QFrame>
#include <QFontDatabase>
#include <QSpacerItem>
#include <QtMath>
#include <QTimer>
#include <QProgressBar>
#include <algorithm>

namespace
{

// 颜色常量：用 QRgb 整数构造，避免 clazy-qcolor-from-literal 警告，
// 也避免每次字符串解析。值可以直接改这里统一配色。
constexpr QRgb kColorAlarm = 0xef5350;   // 报警/偏差红
constexpr QRgb kColorRunning = 0x66bb6a; // 运行绿
constexpr QRgb kColorMuted = 0x9a9a9a;   // 停止/灰色
constexpr int freshnessMs = 2000;

QString fmt(double value, int decimals, const QString &unit)
{
    if (!qIsFinite(value))
        return QStringLiteral("--");
    return QString::number(value, 'f', decimals) + QLatin1Char(' ') + unit;
}

} // namespace

StatusPanel::StatusPanel(QWidget *parent) : QWidget(parent)
{
    setObjectName("statusPanel");

    // 卡片外观：深色卡片 + 稍亮的描边。想换配色改这里即可。
    setStyleSheet(QStringLiteral("QFrame#statusCard {"
                                 "  background: #252525;"
                                 "  border: 1px solid #3a3a3a;"
                                 "  border-radius: 6px;"
                                 "}"
                                 "QLabel#statusCardTitle { color: #9a9a9a; font-size: 12px; }"
                                 "QFrame#statusCommBar {"
                                 "  background: #252525;"
                                 "  border: 1px solid #3a3a3a;"
                                 "  border-radius: 6px;"
                                 "}"
                                 "QLabel#statKey { color: #9a9a9a; }"
                                 "QLabel#statValue { color: #e0e0e0; font-weight: 600; }"));

    auto *grid = new QGridLayout(this);
    grid->setContentsMargins(10, 8, 10, 8);
    grid->setSpacing(5);
    for (int col = 0; col < 4; ++col)
        grid->setColumnStretch(col, 1);

    auto *title = new QLabel(tr("状态"), this);
    title->setObjectName("panelTitle");
    QFont titleFont = title->font();
    titleFont.setBold(true);
    title->setFont(titleFont);
    grid->addWidget(title, 0, 0, 1, 4);

    grid->addWidget(createCard(tr("当前破碎率"), &m_lblCrushRate), 1, 0);
    grid->addWidget(createCard(tr("当前含杂率"), &m_lblImpurityRate), 1, 1);
    grid->addWidget(createCard(tr("平均破碎率"), &m_lblCrushAvg), 2, 0);
    grid->addWidget(createCard(tr("平均含杂率"), &m_lblImpurityAvg), 2, 1);

    auto *motor = new QFrame(this);
    motor->setObjectName("statusCard");
    auto *motorLayout = new QVBoxLayout(motor);
    motorLayout->setContentsMargins(8, 6, 8, 6);
    motorLayout->setSpacing(5);
    auto *motorTitle = new QLabel(tr("电机"), motor);
    motorTitle->setObjectName("statusCardTitle");
    motorLayout->addWidget(motorTitle);
    motorLayout->addStretch();
    motorLayout->addWidget(createStatItem(tr("实际转速"), &m_lblRpm));
    motorLayout->addWidget(createStatItem(tr("目标转速"), &m_lblRpmTarget));
    motorLayout->addWidget(createStatItem(tr("跟随偏差"), &m_lblRpmError));
    m_lblRpmError->setToolTip(tr("实际转速减去目标转速"));
    motorLayout->addWidget(createStatItem(tr("运行状态"), &m_lblRunState));
    motorLayout->addStretch();
    grid->addWidget(motor, 1, 2, 2, 2);

    auto *actuator = createCard(tr("推杆行程"), &m_lblActuatorPosition);
    m_lblActuatorPosition->setObjectName("actuatorPositionValue");
    m_actuatorProgress = new QProgressBar(actuator);
    m_actuatorProgress->setObjectName("actuatorProgress");
    m_actuatorProgress->setRange(0, 1000);
    m_actuatorProgress->setFixedHeight(5);
    m_actuatorProgress->setTextVisible(false);
    m_actuatorProgress->setValue(0);
    actuator->layout()->addWidget(m_actuatorProgress);
    grid->addWidget(actuator, 3, 0, 1, 2);
    auto *autoMode = createCard(tr("自动控制状态"), &m_lblAutoMode);
    m_lblAutoMode->setObjectName("autoControlStateValue");
    grid->addWidget(autoMode, 3, 2, 1, 2);

    // 通信统计
    auto *commBar = new QFrame(this);
    commBar->setObjectName("statusCommBar");
    auto *commLayout = new QGridLayout(commBar);
    commLayout->setContentsMargins(12, 6, 12, 6);
    commLayout->setHorizontalSpacing(16);
    commLayout->setVerticalSpacing(4);
    commLayout->addWidget(createStatItem(tr("帧数"), &m_lblFrames), 0, 0);
    commLayout->addWidget(createStatItem(tr("错误"), &m_lblErrors), 0, 1);
    commLayout->addWidget(createStatItem(tr("更新频率"), &m_lblHz), 1, 0);
    commLayout->addWidget(createStatItem(tr("最后更新"), &m_lblLastUpdate), 1, 1);
    grid->addWidget(commBar, 4, 0, 1, 4);

    // 剩余高度留白，避免卡片被纵向拉得很高
    grid->addItem(new QSpacerItem(0, 0, QSizePolicy::Minimum, QSizePolicy::Expanding), 5, 0, 1, 4);

    auto *freshnessTimer = new QTimer(this);
    freshnessTimer->setInterval(250);
    connect(freshnessTimer, &QTimer::timeout, this, &StatusPanel::refreshFreshness);
    freshnessTimer->start();
    reset();
}

QFrame *StatusPanel::createCard(const QString &title, QLabel **valueLabel)
{
    auto *card = new QFrame(this);
    card->setObjectName("statusCard");
    card->setSizePolicy(QSizePolicy::Preferred, QSizePolicy::Fixed);

    auto *layout = new QVBoxLayout(card);
    layout->setContentsMargins(8, 6, 8, 6);
    layout->setSpacing(3);

    auto *titleLabel = new QLabel(title, card);
    titleLabel->setObjectName("statusCardTitle");

    auto *value = new QLabel(QStringLiteral("--"), card);
    value->setObjectName("statusCardValue");
    QFont valueFont = value->font();
    valueFont.setStyleName(QString());
    valueFont.setPointSize(12);
    valueFont.setItalic(false);
    valueFont.setBold(true);
    value->setFont(valueFont);

    layout->addWidget(titleLabel);
    layout->addWidget(value);

    *valueLabel = value;
    return card;
}

QFrame *StatusPanel::createStatItem(const QString &key, QLabel **valueLabel)
{
    auto *item = new QFrame(this);
    auto *layout = new QHBoxLayout(item);
    layout->setContentsMargins(0, 0, 0, 0);
    layout->setSpacing(4);

    auto *keyLabel = new QLabel(key, item);
    keyLabel->setObjectName("statKey");
    auto *value = new QLabel(QStringLiteral("--"), item);
    value->setObjectName("statValue");

    layout->addWidget(keyLabel);
    layout->addWidget(value);

    *valueLabel = value;
    return item;
}

void StatusPanel::setValue(QLabel *label, const QString &text, const QColor &color)
{
    // QLabel::setText 内部已做相等判断，文本没变是零成本的。
    label->setText(text);

    // 空颜色 = 用样式表里的默认颜色；否则用内联样式覆盖前景色。
    // 只有颜色真正变化时才 setStyleSheet，避免每帧触发样式重解析。
    const QString css =
        color.isValid() ? QStringLiteral("color: %1;").arg(color.name()) : QString();
    if (label->styleSheet() != css)
        label->setStyleSheet(css);
}

void StatusPanel::updateStatus(const MachineStatus &status)
{
    m_fromBindings = false;
    m_latest = status;
    m_lastUpdate = QTime::currentTime();
    m_hasData = true;
    m_lastReceived.start();
    refreshFreshness();
}

void StatusPanel::updateTelemetry(const TelemetrySample &sample)
{
    if (!m_connected || m_playback)
        return;
    const auto values = sample.values();
    if (std::none_of(values.cbegin(), values.cbegin() + waveformChannelCount, [](double value)
    {
        return qIsFinite(value);
    }))
        return;
    if (!m_fromBindings)
    {
        reset();
        m_fromBindings = true;
    }

    const std::array<double *, waveformChannelCount> current{
        &m_latest.crushRate, &m_latest.impurityRate, &m_latest.rpm, &m_latest.rpmTarget, &m_latest.actuatorPosition
    };
    const std::array<double *, 2> averages{&m_latest.crushRateAvg, &m_latest.impurityRateAvg};
    for (int channel = 0; channel < waveformChannelCount; ++channel)
    {
        const double value = values[channel];
        if (!qIsFinite(value))
            continue;
        *current[channel] = value;
        m_channelAge[channel].start();
        if (channel < int(averages.size()))
        {
            auto &average = *averages[channel];
            const auto count = ++m_qualityCount[channel];
            average = count == 1 ? value : average + (value - average) / double(count);
        }
    }

    const bool resuming = !m_hasData || m_lastReceived.elapsed() >= freshnessMs;
    ++m_latest.frames;
    if (resuming)
    {
        m_rateFrames = 0;
        m_latest.updateHz = qQNaN();
        m_rateClock.start();
    }
    else
    {
        ++m_rateFrames;
        if (const auto elapsed = m_rateClock.elapsed(); elapsed >= 1000)
        {
            m_latest.updateHz = double(m_rateFrames) * 1000.0 / double(elapsed);
            m_rateFrames = 0;
            m_rateClock.start();
        }
    }
    m_lastUpdate = QTime::currentTime();
    m_hasData = true;
    m_lastReceived.start();
    if (resuming)
        refreshFreshness();
}

void StatusPanel::reset()
{
    m_latest = {};
    m_fromBindings = false;
    m_hasData = false;
    m_lastReceived.invalidate();
    m_lastUpdate = {};
    m_channelAge = {};
    m_qualityCount = {};
    m_rateClock.invalidate();
    m_rateFrames = 0;
    refreshFreshness();
}

void StatusPanel::setConnected(bool connected)
{
    m_autoMode.reset();
    m_lastAutoMode.invalidate();
    m_connected = connected;
    if (connected)
    {
        m_playback = false;
        reset();
    }
    refreshFreshness();
}

bool StatusPanel::updateAutoMode(bool enabled)
{
    if (!m_connected || m_playback)
        return false;
    const bool changed = m_autoMode && *m_autoMode != enabled;
    m_autoMode = enabled;
    m_lastAutoMode.start();
    refreshFreshness();
    return changed;
}

void StatusPanel::setReplayMode(bool playback)
{
    if (m_playback == playback)
        return;
    m_playback = playback;
    reset();
}

void StatusPanel::refreshFreshness()
{
    const bool fresh =
        m_connected && m_hasData && m_lastReceived.isValid() && m_lastReceived.elapsed() < freshnessMs;
    const auto channelFresh = [this, fresh](int channel)
    {
        const auto &age = m_channelAge[channel];
        return fresh && (!m_fromBindings || (age.isValid() && age.elapsed() < freshnessMs));
    };
    const bool rpmFresh = channelFresh(2);
    if (m_playback)
        setValue(m_lblRunState, tr("历史回看"), QColor(kColorMuted));
    else if (!m_connected)
        setValue(m_lblRunState, tr("未连接"), QColor(kColorMuted));
    else if (!m_hasData)
        setValue(m_lblRunState, tr("等待数据"), QColor(kColorMuted));
    else if (!fresh)
        setValue(m_lblRunState, tr("数据过期"), QColor(kColorAlarm));
    else if (m_latest.alarm)
        setValue(m_lblRunState, tr("报警"), QColor(kColorAlarm));
    else if (!rpmFresh || !qIsFinite(m_latest.rpm))
        setValue(m_lblRunState, tr("暂无电机数据"), QColor(kColorMuted));
    else if (m_fromBindings)
        setValue(m_lblRunState, m_latest.rpm == 0 ? tr("转速为零") : tr("转速非零"),
                 QColor(m_latest.rpm == 0 ? kColorMuted : kColorRunning));
    else
        setValue(m_lblRunState, m_latest.running ? tr("运行中") : tr("停止"),
                 QColor(m_latest.running ? kColorRunning : kColorMuted));
    const bool replayValues = m_playback && m_hasData;
    const double rpm = rpmFresh || replayValues ? m_latest.rpm : qQNaN();
    const double target = channelFresh(3) || replayValues ? m_latest.rpmTarget : qQNaN();
    setValue(m_lblRpm, fmt(rpm, 0, "rpm"));
    setValue(m_lblRpmTarget, fmt(target, 0, "rpm"));
    setValue(m_lblRpmError, fmt(rpm - target, 0, "rpm"));

    const bool crushFresh = channelFresh(0);
    const bool impurityFresh = channelFresh(1);
    const QColor staleQuality(0x858585);
    setValue(m_lblCrushRate, fmt(!m_fromBindings || crushFresh ? m_latest.crushRate : qQNaN(), 1, "%"),
             crushFresh ? QColor() : staleQuality);
    setValue(m_lblImpurityRate, fmt(!m_fromBindings || impurityFresh ? m_latest.impurityRate : qQNaN(), 1, "%"),
             impurityFresh ? QColor() : staleQuality);
    setValue(m_lblCrushAvg, fmt(m_latest.crushRateAvg, 1, "%"), crushFresh ? QColor() : staleQuality);
    setValue(m_lblImpurityAvg, fmt(m_latest.impurityRateAvg, 1, "%"), impurityFresh ? QColor() : staleQuality);

    const bool actuatorFresh = channelFresh(4);
    const bool hasActuator = m_hasData && qIsFinite(m_latest.actuatorPosition) &&
                             m_latest.actuatorPosition >= 0 && m_latest.actuatorPosition <= 100 &&
                             (!m_fromBindings || actuatorFresh);
    auto position = hasActuator ? fmt(m_latest.actuatorPosition, 1, "%") : QStringLiteral("--");
    if (hasActuator && qIsFinite(m_latest.actuatorPositionMm))
        position += QStringLiteral(" · ") + fmt(m_latest.actuatorPositionMm, 2, "mm");
    setValue(m_lblActuatorPosition, position,
             actuatorFresh && hasActuator ? QColor() : QColor(kColorMuted));
    m_actuatorProgress->setValue(hasActuator ? qRound(m_latest.actuatorPosition * 10) : 0);
    m_actuatorProgress->setEnabled(actuatorFresh && hasActuator);
    const bool autoModeFresh = m_lastAutoMode.isValid() && m_lastAutoMode.elapsed() < freshnessMs;
    if (m_playback)
        setValue(m_lblAutoMode, tr("历史回看"), QColor(kColorMuted));
    else if (!m_connected)
        setValue(m_lblAutoMode, tr("未连接"), QColor(kColorMuted));
    else if (!m_autoMode || !autoModeFresh)
        setValue(m_lblAutoMode, tr("状态未知"), QColor(kColorMuted));
    else
        setValue(m_lblAutoMode, *m_autoMode ? tr("自动模式") : tr("手动模式"),
                 QColor(*m_autoMode ? kColorRunning : kColorMuted));
    setValue(m_lblFrames, QString::number(m_latest.frames));
    setValue(m_lblErrors, m_fromBindings ? QStringLiteral("--") : QString::number(m_latest.errors),
             m_latest.errors > 0 ? QColor(kColorAlarm) : QColor());
    setValue(m_lblHz, fmt(fresh ? m_latest.updateHz : qQNaN(), 1, "Hz"));
    setValue(m_lblLastUpdate, m_lastUpdate.isValid() ? m_lastUpdate.toString("HH:mm:ss") : QStringLiteral("--"));
}
