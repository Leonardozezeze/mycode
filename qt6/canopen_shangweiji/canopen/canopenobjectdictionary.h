#ifndef CANOPENOBJECTDICTIONARY_H
#define CANOPENOBJECTDICTIONARY_H

#include <QByteArray>
#include <QList>
#include <QMap>
#include <QString>
#include <optional>

struct CanopenObject
{
    quint16 index = 0;
    quint8 subindex = 0;
    QString name;
    quint16 dataType = 0;
    QString access;

    bool readable() const;
    bool writable() const;
    int storageBytes() const;
    QString typeName() const;
    QString formatValue(quint64 bits, int width) const;
    std::optional<double> numericValue(quint64 bits, int width) const;
    std::optional<quint64> parseValue(const QString &text, int width) const;
    static QList<quint16> pdoDataTypes(int width);
};

QString canopenObjectAddress(quint16 index, quint8 subindex);

class CanopenObjectDictionary
{
public:
    CanopenObjectDictionary();
    const QMap<quint32, CanopenObject> &entries() const { return m_entries; }
    const CanopenObject *find(quint16 index, quint8 subindex) const;
    bool loadEds(const QByteArray &data, QString &error);

private:
    QMap<quint32, CanopenObject> m_entries;
};

#endif
