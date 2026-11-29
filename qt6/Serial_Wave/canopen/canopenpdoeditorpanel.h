#ifndef CANOPENPDOEDITORPANEL_H
#define CANOPENPDOEDITORPANEL_H

#include "canopenclient.h"
#include <QWidget>

class QCheckBox;
class QComboBox;
class QLabel;
class QPlainTextEdit;
class QPushButton;
class QSpinBox;

class CanopenPdoEditorPanel : public QWidget
{
    Q_OBJECT
public:
    explicit CanopenPdoEditorPanel(CanopenClient *client, QWidget *parent);
    void refreshControls();

private:
    std::optional<CanopenClient::PdoConfiguration> draft() const;
    void updateConfiguration();

    CanopenClient *m_client;
    QComboBox *m_pdo;
    QPushButton *m_load;
    QPushButton *m_apply;
    QSpinBox *m_cobId;
    QCheckBox *m_enabled;
    QSpinBox *m_type;
    QSpinBox *m_timer;
    QPlainTextEdit *m_mapping;
    QLabel *m_original;
    QLabel *m_preview;
    QLabel *m_status;
    int m_loadedSelection = -1;
    bool m_populated = false;
};

#endif
