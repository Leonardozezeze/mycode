#include "canopenobjectdictionary.h"

#include <QCoreApplication>
#include <QRegularExpression>
#include <QtNumeric>
#include <cstring>
#include <limits>

namespace
{
constexpr quint16 booleanType = 0x0001;
constexpr quint16 integer8Type = 0x0002;
constexpr quint16 integer16Type = 0x0003;
constexpr quint16 integer32Type = 0x0004;
constexpr quint16 unsigned8Type = 0x0005;
constexpr quint16 unsigned16Type = 0x0006;
constexpr quint16 unsigned32Type = 0x0007;
constexpr quint16 real32Type = 0x0008;
constexpr quint16 real64Type = 0x0011;
constexpr quint16 integer64Type = 0x0015;
constexpr quint16 unsigned64Type = 0x001B;

quint32 objectKey(quint16 index, quint8 subindex)
{
    return (quint32(index) << 8) | subindex;
}

QString objectText(const char *text)
{
    return QCoreApplication::translate("CanopenObjectDictionary", text);
}

template <typename Float, typename Bits>
Float decodeFloat(Bits bits)
{
    Float value;
    static_assert(sizeof(value) == sizeof(bits));
    std::memcpy(&value, &bits, sizeof(value));
    return value;
}
}

bool CanopenObject::readable() const
{
    return access.isEmpty() || access == QStringLiteral("ro") || access == QStringLiteral("const") ||
           (writable() && access != QStringLiteral("wo"));
}

bool CanopenObject::writable() const
{
    return access == QStringLiteral("rw") || access == QStringLiteral("wo") ||
           access == QStringLiteral("rwr") || access == QStringLiteral("rww");
}

int CanopenObject::storageBytes() const
{
    switch (dataType)
    {
    case booleanType:
    case integer8Type:
    case unsigned8Type: return 1;
    case integer16Type:
    case unsigned16Type: return 2;
    case integer32Type:
    case unsigned32Type:
    case real32Type: return 4;
    case integer64Type:
    case unsigned64Type:
    case real64Type: return 8;
    default: return 0;
    }
}

QString CanopenObject::typeName() const
{
    switch (dataType)
    {
    case booleanType: return QStringLiteral("BOOLEAN");
    case integer8Type: return QStringLiteral("INTEGER8");
    case integer16Type: return QStringLiteral("INTEGER16");
    case integer32Type: return QStringLiteral("INTEGER32");
    case integer64Type: return QStringLiteral("INTEGER64");
    case unsigned8Type: return QStringLiteral("UNSIGNED8");
    case unsigned16Type: return QStringLiteral("UNSIGNED16");
    case unsigned32Type: return QStringLiteral("UNSIGNED32");
    case unsigned64Type: return QStringLiteral("UNSIGNED64");
    case real32Type: return QStringLiteral("REAL32");
    case real64Type: return QStringLiteral("REAL64");
    default: return dataType ? QStringLiteral("0x%1").arg(dataType, 4, 16, QLatin1Char('0')) : QString{};
    }
}

QString CanopenObject::formatValue(quint64 bits, int width) const
{
    if (dataType == booleanType)
        return (width == 1 || width == 8) && bits <= 1
            ? (bits ? QStringLiteral("true") : QStringLiteral("false")) : QString{};
    if (width != storageBytes() * 8)
        return {};
    switch (dataType)
    {
    case integer8Type: return QString::number(qint8(bits));
    case integer16Type: return QString::number(qint16(bits));
    case integer32Type: return QString::number(qint32(bits));
    case integer64Type: return QString::number(qint64(bits));
    case unsigned8Type:
    case unsigned16Type:
    case unsigned32Type:
    case unsigned64Type: return QString::number(bits);
    case real32Type: return QString::number(decodeFloat<float>(quint32(bits)), 'g', 9);
    case real64Type: return QString::number(decodeFloat<double>(bits), 'g', 17);
    default: return {};
    }
}

std::optional<double> CanopenObject::numericValue(quint64 bits, int width) const
{
    if (dataType == booleanType)
        return (width == 1 || width == 8) && bits <= 1 ? std::optional<double>(double(bits)) : std::nullopt;
    if (width != storageBytes() * 8)
        return std::nullopt;
    switch (dataType)
    {
    case integer8Type: return qint8(bits);
    case integer16Type: return qint16(bits);
    case integer32Type: return qint32(bits);
    case integer64Type: return double(qint64(bits));
    case unsigned8Type:
    case unsigned16Type:
    case unsigned32Type:
    case unsigned64Type: return double(bits);
    case real32Type: return decodeFloat<float>(quint32(bits));
    case real64Type: return decodeFloat<double>(bits);
    default: return std::nullopt;
    }
}

QList<quint16> CanopenObject::pdoDataTypes(int width)
{
    constexpr quint16 types[] = {booleanType, integer8Type, unsigned8Type, integer16Type, unsigned16Type,
                                 integer32Type, unsigned32Type, real32Type, integer64Type, unsigned64Type, real64Type};
    QList<quint16> compatible;
    CanopenObject object;
    for (const auto type : types)
    {
        object.dataType = type;
        if (object.numericValue(0, width))
            compatible.append(type);
    }
    return compatible;
}

std::optional<quint64> CanopenObject::parseValue(const QString &text, int width) const
{
    if (width < 1 || width > 64)
        return std::nullopt;
    const auto value = text.trimmed();
    const quint64 mask = width == 64 ? ~quint64(0) : (quint64(1) << width) - 1;
    bool ok = false;
    if (value.startsWith(QStringLiteral("0x"), Qt::CaseInsensitive))
    {
        const auto raw = value.mid(2).toULongLong(&ok, 16);
        return ok && raw <= mask ? std::optional<quint64>(raw) : std::nullopt;
    }
    if (dataType == booleanType && (width == 1 || width == 8))
    {
        if (value == QStringLiteral("1") || value.compare(QStringLiteral("true"), Qt::CaseInsensitive) == 0)
            return 1;
        if (value == QStringLiteral("0") || value.compare(QStringLiteral("false"), Qt::CaseInsensitive) == 0)
            return 0;
        return std::nullopt;
    }
    if (width != storageBytes() * 8)
        return std::nullopt;

    switch (dataType)
    {
    case integer8Type:
    case integer16Type:
    case integer32Type:
    case integer64Type:
    {
        const auto number = value.toLongLong(&ok, 10);
        const qint64 maximum = qint64(mask >> 1);
        if (ok && number >= -maximum - 1 && number <= maximum)
            return quint64(number) & mask;
        return std::nullopt;
    }
    case unsigned8Type:
    case unsigned16Type:
    case unsigned32Type:
    case unsigned64Type:
    {
        const auto number = value.toULongLong(&ok, 10);
        return ok && number <= mask ? std::optional<quint64>(number) : std::nullopt;
    }
    case real32Type:
    {
        const float number = value.toFloat(&ok);
        if (!ok || !qIsFinite(number))
            return std::nullopt;
        quint32 raw;
        std::memcpy(&raw, &number, sizeof(raw));
        return raw;
    }
    case real64Type:
    {
        const double number = value.toDouble(&ok);
        if (!ok || !qIsFinite(number))
            return std::nullopt;
        quint64 raw;
        std::memcpy(&raw, &number, sizeof(raw));
        return raw;
    }
    default: return std::nullopt;
    }
}

QString canopenObjectAddress(quint16 index, quint8 subindex)
{
    return QStringLiteral("0x%1:%2")
        .arg(QString::number(index, 16).rightJustified(4, QLatin1Char('0')).toUpper(),
             QString::number(subindex, 16).rightJustified(2, QLatin1Char('0')).toUpper());
}

CanopenObjectDictionary::CanopenObjectDictionary()
{
    const auto add = [this](quint16 index, quint8 subindex, const char *name, quint16 type, const char *access)
    {
        m_entries.insert(objectKey(index, subindex), {index, subindex, objectText(name), type,
                                                        QString::fromLatin1(access)});
    };
    add(0x1000, 0, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "设备类型"), unsigned32Type, "const");
    add(0x1001, 0, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "错误寄存器"), unsigned8Type, "ro");
    add(0x1003, 0, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "错误历史条目数"), unsigned8Type, "rw");
    add(0x1005, 0, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "SYNC COB-ID"), unsigned32Type, "rw");
    add(0x1006, 0, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "通信周期（μs）"), unsigned32Type, "rw");
    add(0x1007, 0, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "同步窗口（μs）"), unsigned32Type, "rw");
    add(0x1008, 0, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "设备名称"), 0x0009, "const");
    add(0x1012, 0, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "TIME COB-ID"), unsigned32Type, "rw");
    add(0x1014, 0, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "EMCY COB-ID"), unsigned32Type, "rw");
    add(0x1015, 0, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "EMCY 禁止时间"), unsigned16Type, "rw");
    add(0x1016, 0, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "心跳消费者条目数"), unsigned8Type, "ro");
    add(0x1017, 0, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "心跳生产周期（ms）"), unsigned16Type, "rw");
    add(0x1018, 0, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "设备身份条目数"), unsigned8Type, "ro");
    add(0x1018, 1, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "厂商 ID"), unsigned32Type, "ro");
    add(0x1018, 2, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "产品代码"), unsigned32Type, "ro");
    add(0x1018, 3, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "修订号"), unsigned32Type, "ro");
    add(0x1018, 4, QT_TRANSLATE_NOOP("CanopenObjectDictionary", "序列号"), unsigned32Type, "ro");
}

const CanopenObject *CanopenObjectDictionary::find(quint16 index, quint8 subindex) const
{
    const auto it = m_entries.constFind(objectKey(index, subindex));
    return it == m_entries.constEnd() ? nullptr : &it.value();
}

bool CanopenObjectDictionary::loadEds(const QByteArray &data, QString &error)
{
    static const QRegularExpression sectionPattern(
        QStringLiteral(R"(^\[([0-9a-f]{4})(?:sub([0-9a-f]{1,2}))?\]$)"),
        QRegularExpression::CaseInsensitiveOption);
    auto text = QString::fromUtf8(data);
    if (text.contains(QChar::ReplacementCharacter))
        text = QString::fromLatin1(data);
    if (text.startsWith(QChar::ByteOrderMark))
        text.remove(0, 1);

    QMap<quint32, CanopenObject> parsed;
    CanopenObject entry;
    bool objectSection = false;
    const auto record = [&]
    {
        if (objectSection && !entry.name.isEmpty() && (!entry.access.isEmpty() || entry.dataType))
            parsed.insert(objectKey(entry.index, entry.subindex), entry);
    };
    for (const auto lineView : QStringView(text).split(u'\n'))
    {
        const auto comment = lineView.indexOf(u';');
        const auto line = (comment < 0 ? lineView : lineView.left(comment)).trimmed();
        if (line.startsWith(u'['))
        {
            record();
            const auto match = sectionPattern.match(line.toString());
            objectSection = match.hasMatch();
            entry = {};
            if (objectSection)
            {
                entry.index = quint16(match.captured(1).toUInt(nullptr, 16));
                entry.subindex = quint8(match.captured(2).toUInt(nullptr, 16));
            }
            continue;
        }
        const auto equals = line.indexOf(u'=');
        if (!objectSection || equals < 0)
            continue;
        const auto key = line.left(equals).trimmed();
        const auto value = line.mid(equals + 1).trimmed();
        if (key.compare(u"ParameterName", Qt::CaseInsensitive) == 0)
            entry.name = value.toString();
        else if (key.compare(u"DataType", Qt::CaseInsensitive) == 0)
        {
            bool ok = false;
            const auto type = value.toUInt(&ok, value.startsWith(u"0x", Qt::CaseInsensitive) ? 16 : 10);
            if (ok && type <= 0xFFFF)
                entry.dataType = quint16(type);
        }
        else if (key.compare(u"AccessType", Qt::CaseInsensitive) == 0)
            entry.access = value.toString().toLower();
    }
    record();
    if (parsed.isEmpty())
    {
        error = objectText(QT_TRANSLATE_NOOP("CanopenObjectDictionary", "文件中没有可用的对象定义"));
        return false;
    }
    for (auto it = parsed.constBegin(); it != parsed.constEnd(); ++it)
        m_entries.insert(it.key(), it.value());
    error.clear();
    return true;
}
