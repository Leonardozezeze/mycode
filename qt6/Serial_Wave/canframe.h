#ifndef CANFRAME_H
#define CANFRAME_H

#include <QString>

inline constexpr quint32 maxStandardCanId = 0x7FF;
inline constexpr qsizetype maxClassicCanPayload = 8;

inline QString formatCanHexValue(quint32 value, int digits)
{
    return QStringLiteral("0x") + QString::number(value, 16).rightJustified(digits, QLatin1Char('0')).toUpper();
}

inline QString formatStandardCanId(quint32 id)
{
    return formatCanHexValue(id, 3);
}

inline QString formatCanopenNodeId(quint8 id)
{
    return formatCanHexValue(id, 2);
}

#endif // CANFRAME_H
