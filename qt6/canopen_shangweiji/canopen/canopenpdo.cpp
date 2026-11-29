#include "canopenclient.h"
#include "canframe.h"

#include "301/CO_driver.h"
#include "301/CO_SDOclient.h"
#include <QSet>
#include <QtEndian>
#include <utility>

namespace
{
quint64 bitMask(int width)
{
    return width == 64 ? ~quint64(0) : (quint64(1) << width) - 1;
}
}

quint64 CanopenClient::Pdo::rawValue(const PdoField &field) const
{
    quint64 packed = 0;
    for (qsizetype i = 0; i < payload.size(); ++i)
        packed |= quint64(quint8(payload[i])) << (i * 8);
    return (packed >> field.offset) & bitMask(field.bits);
}

QByteArray CanopenClient::Pdo::packValues(const QList<quint64> &values) const
{
    if (fields.isEmpty() || fields.size() != values.size() || bits < 1 || bits > maxClassicCanPayload * 8)
        return {};
    quint64 packed = 0;
    for (qsizetype i = 0; i < fields.size(); ++i)
    {
        const auto &field = fields[i];
        if (field.offset < 0 || field.offset >= bits || field.bits < 1 || field.bits > bits - field.offset ||
            values[i] > bitMask(field.bits))
            return {};
        packed |= values[i] << field.offset;
    }
    QByteArray payload((bits + 7) / 8, '\0');
    for (qsizetype i = 0; i < payload.size(); ++i)
        payload[i] = char(packed >> (i * 8));
    return payload;
}

QString CanopenClient::Pdo::parametersText() const
{
    return CanopenClient::tr("传输类型 %1 · 事件定时器 %2")
        .arg(transmissionType ? QString::number(*transmissionType) : QStringLiteral("—"),
             eventTimerMs ? CanopenClient::tr("%1 ms").arg(*eventTimerMs) : QStringLiteral("—"));
}

bool CanopenClient::consumePdoFrame(quint32 id, const QByteArray &payload)
{
    for (auto it = m_pdos.begin(); it != m_pdos.end(); ++it)
    {
        auto &pdo = it.value();
        if (pdo.fields.isEmpty() || pdo.cobId != id)
            continue;
        if (m_nodeState != NodeState::TimedOut && payload.size() == (pdo.bits + 7) / 8)
        {
            pdo.payload = payload;
            ++pdo.frameCount;
            emit tpdoReceived(it.key());
        }
        return true;
    }
    return false;
}

bool CanopenClient::readPdoMappings(int number)
{
    return startPdoRead(false, number);
}

bool CanopenClient::readRpdoMappings(int number)
{
    return startPdoRead(true, number);
}

bool CanopenClient::canSendRpdo() const
{
    return canReadSdo() && (m_nodeState == NodeState::Operational || m_nodeState == NodeState::Waiting);
}

QString CanopenClient::sendRpdo(int number, const QList<quint64> &values)
{
    if (!canSendRpdo())
        return tr("当前节点状态或总线操作不允许发送 RPDO");
    const auto it = m_rpdos.constFind(number);
    if (it == m_rpdos.cend())
        return tr("请先读取该 RPDO 的映射");
    const auto &pdo = it.value();
    const auto payload = pdo.packValues(values);
    if (payload.isEmpty())
        return tr("RPDO 映射或字段值无效");
    return m_sender(pdo.cobId, payload);
}

bool CanopenClient::startPdoRead(bool receive, int number)
{
    if (!canReadSdo() || number < 0 || number > maxPdoNumber)
        return false;
    m_pdoRead.emplace();
    m_pdoRead->receive = receive;
    m_pdoRead->discover = number == 0;
    m_pdoRead->number = number == 0 ? 0 : number - 1;
    m_pdoRead->lastNumber = number == 0 ? maxPdoNumber - 1 : number - 1;
    if (receive)
    {
        m_rpdos.clear();
        m_rpdoReadError.clear();
        emit rpdoMappingsChanged();
    }
    else
    {
        m_pdos.clear();
        m_pdoReadError.clear();
        emit pdoMappingsChanged();
    }
    readNextPdoEntry();
    return true;
}

void CanopenClient::readNextPdoEntry()
{
    const auto &read = *m_pdoRead;
    using Step = PdoRead::Step;
    const quint16 commIndex = (read.receive ? 0x1400 : 0x1800) + read.number;
    const quint16 mapIndex = (read.receive ? 0x1600 : 0x1A00) + read.number;
    quint16 index = commIndex;
    int sub = 1;
    switch (read.step)
    {
    case Step::CobId: break;
    case Step::Count: index = mapIndex; sub = 0; break;
    case Step::Mapping: index = mapIndex; sub = read.subindex; break;
    case Step::Transmission: sub = 2; break;
    case Step::EventTimer: sub = 5; break;
    }
    if (!beginRead(index, quint8(sub)))
        finishPdoRead(tr("无法发起 SDO 读取"));
}

void CanopenClient::consumePdoEntry(const QByteArray &value, const QString &error, quint32 abortCode)
{
    auto &read = *m_pdoRead;
    auto &pdo = read.pdo;
    using Step = PdoRead::Step;
    if (read.step == Step::Transmission)
    {
        if (error.isEmpty() && value.size() == 1)
            pdo.transmissionType = quint8(value[0]);
        read.step = Step::EventTimer;
        readNextPdoEntry();
        return;
    }
    if (read.step == Step::EventTimer)
    {
        if (error.isEmpty() && value.size() == 2)
            pdo.eventTimerMs = qFromLittleEndian<quint16>(value.constData());
        finishPdo();
        return;
    }
    if (!error.isEmpty())
    {
        const bool missing = read.step == Step::CobId && abortCode == CO_SDO_AB_NOT_EXIST;
        finishPdo(error, missing);
        return;
    }
    if (value.size() != (read.step == Step::Count ? 1 : 4))
    {
        finishPdo(tr("对象长度与映射定义不符"));
        return;
    }

    if (read.step == Step::CobId)
    {
        const auto cobId = qFromLittleEndian<quint32>(value.constData());
        if (cobId & 0x80000000U)
        {
            finishPdo(tr("设备已禁用"));
            return;
        }
        const auto id = quint16(cobId & maxStandardCanId);
        if ((cobId & 0x3FFFF800U) != 0 || CO_IS_RESTRICTED_CAN_ID(id) ||
            id == CO_CAN_ID_SYNC || id == CO_CAN_ID_TIME)
        {
            finishPdo(tr("此 COB-ID 无法用于经典 CANopen PDO"));
            return;
        }
        pdo.cobId = id;
        read.step = Step::Count;
    }
    else if (read.step == Step::Count)
    {
        read.count = quint8(value[0]);
        if (read.count == 0 || read.count > 64)
        {
            finishPdo(read.count == 0 ? tr("设备未配置映射") : tr("映射条目过多"));
            return;
        }
        read.step = Step::Mapping;
    }
    else
    {
        const auto mapping = qFromLittleEndian<quint32>(value.constData());
        const int bits = quint8(mapping);
        if (bits == 0 || pdo.bits + bits > maxClassicCanPayload * 8)
        {
            finishPdo(tr("映射位宽超出经典 CAN PDO 范围"));
            return;
        }
        pdo.fields.append({quint16(mapping >> 16), quint8(mapping >> 8), pdo.bits, bits});
        pdo.bits += bits;
        if (read.subindex++ == read.count)
            read.step = Step::Transmission;
    }
    readNextPdoEntry();
}

void CanopenClient::finishPdo(const QString &status, bool missing)
{
    auto &read = *m_pdoRead;
    if (!status.isEmpty())
    {
        read.pdo = {};
        read.pdo.status = status;
    }
    if (!missing || !read.discover)
    {
        auto &pdos = read.receive ? m_rpdos : m_pdos;
        pdos.insert(read.number, std::move(read.pdo));
    }
    if (read.number < read.lastNumber)
    {
        ++read.number;
        read.step = PdoRead::Step::CobId;
        read.subindex = 1;
        read.count = 0;
        read.pdo = {};
        readNextPdoEntry();
        return;
    }
    finishPdoRead();
}

void CanopenClient::finishPdoRead(const QString &error)
{
    const bool receive = m_pdoRead->receive;
    m_pdoRead.reset();
    auto &pdos = receive ? m_rpdos : m_pdos;
    QSet<quint16> seenIds, duplicateIds;
    for (const auto &pdo : std::as_const(pdos))
    {
        if (pdo.fields.isEmpty())
            continue;
        if (seenIds.contains(pdo.cobId))
            duplicateIds.insert(pdo.cobId);
        seenIds.insert(pdo.cobId);
    }
    for (auto &pdo : pdos)
    {
        if (!pdo.fields.isEmpty() && duplicateIds.contains(pdo.cobId))
        {
            pdo.fields.clear();
            pdo.status = receive ? tr("RPDO 的 COB-ID 重复") : tr("TPDO 的 COB-ID 重复");
        }
    }
    if (receive)
    {
        m_rpdoReadError = error;
        emit rpdoMappingsChanged();
    }
    else
    {
        m_pdoReadError = error;
        emit pdoMappingsChanged();
    }
}
