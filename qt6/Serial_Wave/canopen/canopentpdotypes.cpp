#include "canopentpdotypes.h"
#include "canopensdopanel.h"

CanopenTpdoTypes::CanopenTpdoTypes(CanopenSdoPanel *dictionary, QObject *parent)
    : QObject(parent), m_dictionary(dictionary)
{
    connect(m_dictionary, &CanopenSdoPanel::dictionaryChanged, this, &CanopenTpdoTypes::changed);
}

quint64 CanopenTpdoTypes::key(const CanopenClient::PdoField &field) const
{
    return (quint64(m_dictionary->targetNode()) << 32) | (quint64(field.index) << 16) |
           (quint64(field.subindex) << 8) | quint8(field.bits);
}

CanopenObject CanopenTpdoTypes::object(const CanopenClient::PdoField &field) const
{
    const auto *definition = m_dictionary->dictionary().find(field.index, field.subindex);
    CanopenObject object = definition ? *definition : CanopenObject{field.index, field.subindex, {}, 0, {}};
    if (const auto type = manualType(field))
        object.dataType = type;
    return object;
}

quint16 CanopenTpdoTypes::manualType(const CanopenClient::PdoField &field) const
{
    return m_manualTypes.value(key(field));
}

bool CanopenTpdoTypes::setManualType(const CanopenClient::PdoField &field, quint16 type)
{
    if (type != 0 && !CanopenObject::pdoDataTypes(field.bits).contains(type))
        return false;
    const auto address = key(field);
    if (m_manualTypes.value(address) != type)
    {
        if (type == 0)
            m_manualTypes.remove(address);
        else
            m_manualTypes.insert(address, type);
        emit changed();
    }
    return true;
}
