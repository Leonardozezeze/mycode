#include "commandbar.h"
#include <QBoxLayout>
#include <QLineEdit>
#include <QPushButton>
#include <QComboBox>
#include <QCheckBox>
#include <QLabel>
#include <QKeyEvent>
#include <QSettings>
#include <QRegularExpression>
#include <QInputDialog>
#include <QMenu>
#include <optional>

namespace
{
std::optional<QByteArray> parseHexPayload(QString text)
{
    static const QRegularExpression whitespace(QStringLiteral("\\s"));
    static const QRegularExpression invalidDigit(QStringLiteral("[^0-9a-fA-F]"));
    text.remove(whitespace);
    if (text.size() % 2 || text.contains(invalidDigit))
        return std::nullopt;
    return QByteArray::fromHex(text.toLatin1());
}

void addTerminators(QComboBox *combo, const QString &noEnding)
{
    combo->addItem(QStringLiteral("\\r\\n"), QByteArray("\r\n"));
    combo->addItem(QStringLiteral("\\n"), QByteArray("\n"));
    combo->addItem(QStringLiteral("\\r"), QByteArray("\r"));
    combo->addItem(noEnding, QByteArray());
}
} // namespace

CommandBar::CommandBar(QWidget *parent) : QWidget(parent)
{
    QSettings settings;
    auto *layout = new QVBoxLayout(this);
    layout->setContentsMargins(0, 0, 0, 0);
    layout->setSpacing(5);
    auto *options = new QHBoxLayout;
    auto *title = new QLabel(tr("发送命令"), this);
    title->setObjectName("sectionTitle");
    options->addWidget(title);
    m_format = new QComboBox(this);
    m_format->setObjectName("sendFormatCombo");
    m_format->addItems({tr("文本 UTF-8"), tr("HEX")});
    m_format->setCurrentIndex(settings.value("command/hex", false).toBool() ? 1 : 0);
    m_terminator = new QComboBox(this);
    m_terminator->setObjectName("sendTerminatorCombo");
    addTerminators(m_terminator, tr("无结尾"));
    m_terminator->setCurrentIndex(qBound(0, settings.value("command/terminator", 0).toInt(), 3));
    m_terminator->setToolTip(tr("仅用于文本命令；HEX 模式严格按输入字节发送，不追加换行。"));
    m_keepInput = new QCheckBox(tr("发送后保留"), this);
    m_keepInput->setObjectName("keepCommandCheck");
    m_keepInput->setChecked(settings.value("command/keepInput", false).toBool());
    options->addWidget(m_format);
    options->addWidget(m_terminator);
    options->addStretch();
    options->addWidget(m_keepInput);
    layout->addLayout(options);
    auto *editor = new QHBoxLayout;
    m_input = new QLineEdit(this);
    m_input->setObjectName("commandInput");
    m_input->setMaxLength(16384);
    m_input->setClearButtonEnabled(true);
    m_input->installEventFilter(this);
    m_sendBtn = new QPushButton(tr("发送"), this);
    m_sendBtn->setObjectName("sendCommandButton");
    m_sendBtn->setToolTip(tr("回车发送；连接串口后可用"));
    editor->addWidget(m_input, 1);
    editor->addWidget(m_sendBtn);
    layout->addLayout(editor);
    auto *favorites = new QHBoxLayout;
    m_presets = new QComboBox(this);
    m_presets->setObjectName("commandPresets");
    m_presets->setMinimumContentsLength(12);
    m_presets->setSizeAdjustPolicy(QComboBox::AdjustToMinimumContentsLengthWithIcon);
    auto *save = new QPushButton(tr("收藏"), this);
    auto *remove = new QPushButton(tr("移除"), this);
    m_historyButton = new QPushButton(tr("历史"), this);
    m_historyButton->setObjectName("commandHistoryButton");
    m_historyMenu = new QMenu(m_historyButton);
    m_historyButton->setMenu(m_historyMenu);
    favorites->addWidget(m_presets, 1);
    favorites->addWidget(save);
    favorites->addWidget(remove);
    favorites->addWidget(m_historyButton);
    layout->addLayout(favorites);
    m_feedback = new QLabel(this);
    m_feedback->setObjectName("commandFeedback");
    layout->addWidget(m_feedback);
    for (const auto &item : settings.value("command/presets").toList())
    {
        const auto map = item.toMap();
        Command cmd{map.value("name").toString().left(64), map.value("text").toString().left(16384),
                    map.value("hex").toBool(), qBound(0, map.value("terminator").toInt(), 3)};
        if (!cmd.name.isEmpty() && !cmd.text.isEmpty() && m_saved.size() < 30)
            m_saved.append(cmd);
    }
    rebuildPresets();
    rebuildHistory();
    connect(m_input, &QLineEdit::returnPressed, this, &CommandBar::submit);
    connect(m_sendBtn, &QPushButton::clicked, this, &CommandBar::submit);
    connect(m_input, &QLineEdit::textChanged, this,
            [this]
            {
                if (!m_applying)
                {
                    m_historyIndex = m_history.size();
                    m_presets->setCurrentIndex(0);
                }
                updateEditor();
            });
    connect(m_format, &QComboBox::currentIndexChanged, this,
            [this](int index)
            {
                QSettings().setValue("command/hex", index == 1);
                updateEditor();
            });
    connect(m_terminator, &QComboBox::currentIndexChanged, this,
            [this](int index)
            {
                QSettings().setValue("command/terminator", index);
                updateEditor();
            });
    connect(m_keepInput, &QCheckBox::toggled, this,
            [](bool keep) { QSettings().setValue("command/keepInput", keep); });
    connect(m_presets, &QComboBox::currentIndexChanged, this,
            [this, remove](int index)
            {
                remove->setEnabled(index > 0);
                if (index > 0 && index <= m_saved.size())
                {
                    applyCommand(m_saved[index - 1]);
                    m_historyIndex = m_history.size();
                }
            });
    remove->setEnabled(false);
    connect(save, &QPushButton::clicked, this,
            [this]
            {
                if (m_input->text().isEmpty())
                    return;
                bool accepted = false;
                const auto name = QInputDialog::getText(
                    this, tr("收藏命令"), tr("名称（选择收藏只会填入，不会自动发送）"),
                    QLineEdit::Normal, m_input->text().left(24), &accepted);
                if (accepted)
                    savePreset(name);
            });
    connect(remove, &QPushButton::clicked, this,
            [this]
            {
                const int index = m_presets->currentIndex() - 1;
                if (index >= 0 && index < m_saved.size())
                {
                    m_saved.removeAt(index);
                    writePresets();
                    rebuildPresets();
                }
            });
    setConnected(false);
}
CommandBar::Command CommandBar::currentCommand() const
{
    return {{}, m_input->text(), isHexMode(), m_terminator->currentIndex()};
}
bool CommandBar::isHexMode() const
{
    return m_format->currentIndex() == 1;
}
QByteArray CommandBar::payload(QString *error) const
{
    if (m_input->text().isEmpty())
        return {};
    if (!isHexMode())
        return m_input->text().toUtf8() + m_terminator->currentData().toByteArray();
    const auto bytes = parseHexPayload(m_input->text());
    if (bytes)
        return *bytes;
    if (error)
        *error = tr("HEX 请输入成对十六进制字符，例如 AA 55 01；不加 0x。");
    return {};
}
void CommandBar::updateEditor()
{
    QString error;
    const auto bytes = payload(&error);
    m_terminator->setEnabled(!isHexMode());
    m_sendBtn->setEnabled(m_connected && !bytes.isEmpty() && error.isEmpty());
    m_input->setPlaceholderText(isHexMode() ? tr("例如 AA 55 01（不追加换行）")
                                            : tr("输入命令；回车发送；上下键查看历史"));
    m_feedback->setText(!error.isEmpty()
                            ? error
                            : tr("%1 字节%2")
                                  .arg(bytes.size())
                                  .arg(m_connected ? QString() : tr(" · 未连接，可先编辑和收藏")));
    const auto style =
        error.isEmpty() ? QStringLiteral("color: #8a8a8a;") : QStringLiteral("color: #ffb347;");
    if (m_feedback->styleSheet() != style)
        m_feedback->setStyleSheet(style);
}
void CommandBar::setConnected(bool connected)
{
    m_connected = connected;
    updateEditor();
}
void CommandBar::submit()
{
    QString error;
    const auto bytes = payload(&error);
    if (!m_connected || bytes.isEmpty() || !error.isEmpty())
    {
        updateEditor();
        return;
    }
    emit commandSubmitted(bytes);
}
void CommandBar::applyCommand(const Command &command)
{
    m_applying = true;
    m_format->setCurrentIndex(command.hex ? 1 : 0);
    m_terminator->setCurrentIndex(qBound(0, command.terminator, 3));
    m_input->setText(command.text);
    m_applying = false;
    updateEditor();
}
void CommandBar::acceptSubmission()
{
    const auto command = currentCommand();
    for (int i = m_history.size() - 1; i >= 0; --i)
        if (m_history[i].text == command.text && m_history[i].hex == command.hex &&
            m_history[i].terminator == command.terminator)
            m_history.removeAt(i);
    m_history.append(command);
    if (m_history.size() > 50)
        m_history.removeFirst();
    m_historyIndex = m_history.size();
    m_draft = {};
    if (!m_keepInput->isChecked())
        m_input->clear();
    rebuildHistory();
    updateEditor();
}
void CommandBar::rebuildHistory()
{
    m_historyMenu->clear();
    m_historyButton->setEnabled(!m_history.isEmpty());
    for (int i = m_history.size() - 1; i >= 0; --i)
    {
        const auto command = m_history[i];
        const auto title = (command.hex ? QStringLiteral("HEX  ") : QStringLiteral("TXT  ")) +
                           command.text.left(40);
        m_historyMenu->addAction(title, this,
                                 [this, command]
                                 {
                                     applyCommand(command);
                                     m_historyIndex = m_history.size();
                                     m_input->setFocus();
                                 });
    }
}
bool CommandBar::savePreset(const QString &name)
{
    QString error;
    const auto bytes = payload(&error);
    const auto label = name.trimmed().left(64);
    if (label.isEmpty() || bytes.isEmpty() || !error.isEmpty())
        return false;
    auto command = currentCommand();
    command.name = label;
    int index = -1;
    for (int i = 0; i < m_saved.size(); ++i)
        if (m_saved[i].name == label)
        {
            index = i;
            break;
        }
    if (index < 0)
    {
        if (m_saved.size() >= 30)
        {
            m_feedback->setText(tr("最多收藏 30 条命令，请先移除一条。"));
            return false;
        }
        m_saved.append(command);
    }
    else
        m_saved[index] = command;
    writePresets();
    rebuildPresets();
    return true;
}
void CommandBar::writePresets()
{
    QVariantList saved;
    for (const auto &c : m_saved)
    {
        QVariantMap map;
        map["name"] = c.name;
        map["text"] = c.text;
        map["hex"] = c.hex;
        map["terminator"] = c.terminator;
        saved.append(map);
    }
    QSettings().setValue("command/presets", saved);
}
void CommandBar::rebuildPresets()
{
    m_presets->clear();
    m_presets->addItem(tr("常用命令…"));
    for (const auto &c : m_saved)
        m_presets->addItem(c.name);
    m_presets->setCurrentIndex(0);
}
bool CommandBar::eventFilter(QObject *object, QEvent *event)
{
    if (object == m_input && event->type() == QEvent::KeyPress && !m_history.isEmpty())
    {
        const int key = static_cast<QKeyEvent *>(event)->key();
        if (key == Qt::Key_Up || key == Qt::Key_Down)
        {
            if (m_historyIndex == m_history.size())
                m_draft = currentCommand();
            m_historyIndex =
                qBound(0, m_historyIndex + (key == Qt::Key_Up ? -1 : 1), int(m_history.size()));
            applyCommand(m_historyIndex == m_history.size() ? m_draft : m_history[m_historyIndex]);
            return true;
        }
    }
    return QWidget::eventFilter(object, event);
}
