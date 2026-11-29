#ifndef CANOPENCOMMANDDECK_H
#define CANOPENCOMMANDDECK_H

#include "project/signaltypes.h"

#include <QWidget>

class CanopenClient;
class CanopenSdoPanel;
class ProjectContext;
class QGridLayout;
class QLabel;
class QPushButton;

// 快捷指令台：按钮完全由工程配置的 commands 生成，代码里没有任何写死的指令。
//
// 换一个工程文件，这里就换一套按钮——这正是「接新项目不改代码」的落点。
// SDO 读写是异步的，结果经 CanopenClient 的 readFinished/writeFinished 回来，
// 用 m_pending 记住是哪条指令在等，避免把别的面板的操作结果显示到这里。
class CanopenCommandDeck : public QWidget
{
    Q_OBJECT
public:
    CanopenCommandDeck(CanopenClient *client, CanopenSdoPanel *dictionary, ProjectContext *project,
                       QWidget *parent);

signals:
    // UART 类指令需要串口面板，由 MainWindow 接线。
    void uartCommandRequested(const QByteArray &payload, bool hex);

private:
    void rebuild();
    void refreshEnabled();
    // 按行号执行，m_pending 也用它标记是哪条指令在等异步结果。
    void run(int row);
    void report(const QString &text, bool isError = false);
    QByteArray sdoPayload(const CommandDefinition &command, QString &error) const;
    bool selectNodeFor(const CommandDefinition &command, QString &error);

    CanopenClient *m_client;
    CanopenSdoPanel *m_dictionary;
    ProjectContext *m_project;
    QGridLayout *m_grid = nullptr;
    QLabel *m_summary = nullptr;
    QLabel *m_result = nullptr;
    QList<QPushButton *> m_buttons;
    QList<CommandDefinition> m_commands;
    int m_pending = -1; // 正在等待异步结果的指令行号
};

#endif // CANOPENCOMMANDDECK_H
