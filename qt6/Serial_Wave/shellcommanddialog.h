#ifndef SHELLCOMMANDDIALOG_H
#define SHELLCOMMANDDIALOG_H

#include <QByteArray>
#include <QDialog>
#include <QStringList>

class QLabel;
class QPushButton;
class QTableWidget;
class QTimer;

class ShellCommandDialog : public QDialog
{
    Q_OBJECT
public:
    explicit ShellCommandDialog(QWidget *parent = nullptr);
    void setConnected(bool connected);
    void query();
    void receive(const QByteArray &bytes);
    void sendFailed(const QString &error = {});

signals:
    void queryRequested();

private:
    void consumeBytes(const QByteArray &bytes);
    void handleLine(const QByteArray &line);
    void finish(const QString &message);

    QLabel *m_status;
    QPushButton *m_refresh;
    QTableWidget *m_table;
    QTimer *m_timeout;
    QByteArray m_pending;
    QList<QStringList> m_rows;
    qsizetype m_receivedBytes = 0;
    bool m_inReport = false;
    bool m_connected = false;
};

#endif
