#ifndef MAINWINDOW_H
#define MAINWINDOW_H
#include <QMainWindow>
#include <QStringList>
class CommandBar;
class WavePanel;
class RecordingPanel;
class StatusPanel;
class QDockWidget;
class QCloseEvent;
class QAction;
class QToolBar;
class LogPanel;
class ProjectContext;
class QTimer;
class QShowEvent;
class MainWindow : public QMainWindow
{
    Q_OBJECT
public:
    explicit MainWindow(QWidget *parent = nullptr);
    ~MainWindow() override;

public slots:
    void resetLayout();

protected:
    void closeEvent(QCloseEvent *event) override;
    void showEvent(QShowEvent *event) override;

private:
    void sizeConsoleDock();
    void autoExportRecording();
    void appendDeviceText(const QByteArray &bytes);
    void flushDeviceText();
    void queueRawReceive(const QByteArray &bytes);
    void flushRawReceive();
    void clearReceiveBatch();
    void logConsoleTransmission(const QString &message);
    // 工程（信号表 + 图表 + 状态卡 + 快捷指令）的菜单动作。
    void newProject();
    void openProject();
    void saveProject();
    void saveProjectAs();
    // 未保存的改动会随新建/打开丢失，先问一次。返回 false 表示用户取消。
    bool confirmDiscardProject();
    void updateProjectTitle();
    ProjectContext *m_project = nullptr;
    CommandBar *m_commandBar = nullptr;
    WavePanel *m_wavePanel = nullptr;
    RecordingPanel *m_recordingPanel = nullptr;
    StatusPanel *m_statusPanel = nullptr;
    QDockWidget *m_logDock = nullptr;
    QAction *m_consoleAction = nullptr;
    QToolBar *m_viewToolbar = nullptr;
    LogPanel *m_logPanel = nullptr;
    QTimer *m_rawReceiveTimer = nullptr;
    QTimer *m_textReceiveTimer = nullptr;
    QByteArray m_rawReceiveBuffer;
    quint64 m_rawReceiveOmitted = 0;
    bool m_applyDefaultConsoleWidth = true;
    QByteArray m_rxText;
};
#endif
