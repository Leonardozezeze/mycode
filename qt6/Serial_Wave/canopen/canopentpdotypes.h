#ifndef CANOPENTPDOTYPES_H
#define CANOPENTPDOTYPES_H

#include "canopenclient.h"
#include "canopenobjectdictionary.h"

class CanopenSdoPanel;

class CanopenTpdoTypes : public QObject
{
    Q_OBJECT
public:
    explicit CanopenTpdoTypes(CanopenSdoPanel *dictionary, QObject *parent = nullptr);

    CanopenObject object(const CanopenClient::PdoField &field) const;
    quint16 manualType(const CanopenClient::PdoField &field) const;
    bool setManualType(const CanopenClient::PdoField &field, quint16 type);

signals:
    void changed();

private:
    quint64 key(const CanopenClient::PdoField &field) const;

    CanopenSdoPanel *m_dictionary;
    QMap<quint64, quint16> m_manualTypes;
};

#endif
