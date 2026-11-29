#ifndef CANOPENSDOPANEL_H
#define CANOPENSDOPANEL_H

#include "canopenobjectdictionary.h"

#include <QWidget>

class CanopenClient;
class QLabel;
class QLineEdit;
class QPushButton;
class QSpinBox;
class QTreeWidget;

class CanopenSdoPanel : public QWidget
{
    Q_OBJECT
public:
    CanopenSdoPanel(CanopenClient *client, quint8 node, QWidget *parent);
    quint8 targetNode() const { return m_node; }
    const CanopenObjectDictionary &dictionary() const;
    void setTargetNode(quint8 node);
    void clearImportedDictionaries();
    void refreshControls();

signals:
    void operationChanged();
    void dictionaryChanged();

private:
    const CanopenObject *currentObject() const;
    QByteArray writeValue() const;
    void rebuildTree();
    void importEds();

    CanopenClient *m_client;
    quint8 m_node;
    CanopenObjectDictionary m_standardDictionary;
    QMap<quint8, CanopenObjectDictionary> m_imported;
    QLineEdit *m_search;
    QTreeWidget *m_tree;
    QSpinBox *m_index;
    QSpinBox *m_subindex;
    QLineEdit *m_input;
    QLabel *m_result;
    QPushButton *m_read;
    QPushButton *m_write;
};

#endif
