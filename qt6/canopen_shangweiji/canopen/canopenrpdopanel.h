#ifndef CANOPENRPDOPANEL_H
#define CANOPENRPDOPANEL_H

#include "canopenclient.h"

#include <QList>
#include <QWidget>
#include <optional>

class CanopenSdoPanel;
class QComboBox;
class QLabel;
class QPushButton;
class QSpinBox;
class QTableWidget;

class CanopenRpdoPanel : public QWidget
{
    Q_OBJECT
public:
    CanopenRpdoPanel(CanopenClient *client, CanopenSdoPanel *dictionary, QWidget *parent);
    void refreshControls();

private:
    void rebuildRpdoList();
    const CanopenClient::Pdo *selectedPdo() const;
    void rebuildFields();
    std::optional<QList<quint64>> fieldValues() const;

    CanopenClient *m_client;
    CanopenSdoPanel *m_dictionary;
    QPushButton *m_scan;
    QSpinBox *m_readNumber;
    QComboBox *m_pdo;
    QLabel *m_parameters;
    QTableWidget *m_fields;
    QLabel *m_preview;
    QLabel *m_result;
    QPushButton *m_send;
    QPushButton *m_sync;
    QSpinBox *m_syncPeriod;
    QSpinBox *m_syncOverflow;
    QPushButton *m_periodicSync;
};

#endif
