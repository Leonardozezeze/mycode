#include "canopenclient.h"
#include "canframe.h"

#include "301/CO_SDOclient.h"
#include <QtEndian>

namespace
{
constexpr quint32 disabledBit = 0x80000000U;

template <typename T>
QByteArray littleEndianBytes(T value)
{
    QByteArray bytes(sizeof(T), '\0');
    qToLittleEndian(value, bytes.data());
    return bytes;
}
}

bool CanopenClient::PdoConfiguration::operator==(const PdoConfiguration &other) const
{
    return cobId == other.cobId && transmissionType == other.transmissionType &&
           eventTimerMs == other.eventTimerMs && mapping == other.mapping;
}

quint16 CanopenClient::editCommunicationIndex() const
{
    return quint16((m_editReceive ? 0x1400 : 0x1800) + m_editNumber);
}

quint16 CanopenClient::editMappingIndex() const
{
    return quint16((m_editReceive ? 0x1600 : 0x1A00) + m_editNumber);
}

bool CanopenClient::readPdoConfiguration(bool receive, int number)
{
    if (!canReadSdo() || number < 0 || number >= 4)
        return false;
    m_editReceive = receive;
    m_editNumber = number;
    m_pdoOriginal.reset();
    m_pdoObserved.reset();
    m_pdoObservationComplete = false;
    m_pdoEdit.emplace();
    startPdoConfigurationRead(PdoEdit::Phase::Load);
    return true;
}

bool CanopenClient::canApplyPdoConfiguration() const
{
    return canReadSdo() && m_pdoOriginal && m_pdoObserved && m_pdoObservationComplete &&
           *m_pdoOriginal == *m_pdoObserved &&
           (m_nodeState == NodeState::PreOperational || m_nodeState == NodeState::Waiting);
}

QString CanopenClient::applyPdoConfiguration(const PdoConfiguration &desired)
{
    if (!canApplyPdoConfiguration() || !desired.cobId || !m_pdoOriginal->cobId)
        return tr("请先读取配置，并将节点切换到预运行");

    const auto cobId = *desired.cobId;
    const auto id = quint16(cobId & maxStandardCanId);
    if (((cobId | *m_pdoOriginal->cobId) & 0x3FFFF800U) || CO_IS_RESTRICTED_CAN_ID(id) ||
        id == CO_CAN_ID_SYNC || id == CO_CAN_ID_TIME ||
        ((cobId ^ *m_pdoOriginal->cobId) & 0x40000000U))
        return tr("无效的 11 位 PDO COB-ID 或 COB-ID 标志");
    if (desired.transmissionType.has_value() != m_pdoOriginal->transmissionType.has_value() ||
        desired.eventTimerMs.has_value() != m_pdoOriginal->eventTimerMs.has_value())
        return tr("只能修改设备已提供的通信参数");
    if (desired.transmissionType != m_pdoOriginal->transmissionType && *desired.transmissionType > 240 &&
        *desired.transmissionType < 254)
        return tr("传输类型须为 0～240、254 或 255");

    int length = 0;
    for (const auto entry : desired.mapping)
    {
        const int bits = quint8(entry);
        length += bits;
        if (bits == 0 || length > maxClassicCanPayload * 8)
            return tr("每个映射字段须至少占 1 位，总长度最多 64 位");
    }
    if (desired.mapping.isEmpty() && (cobId & disabledBit) == 0)
        return tr("配置至少一个字段后才能启用 PDO");

    m_pdoEdit.emplace();
    m_pdoEdit->desired = desired;
    startPdoConfigurationRead(PdoEdit::Phase::Preflight);
    return {};
}

void CanopenClient::startPdoConfigurationRead(PdoEdit::Phase phase)
{
    auto &edit = *m_pdoEdit;
    edit.phase = phase;
    edit.observed = {};
    const auto comm = editCommunicationIndex();
    const auto map = editMappingIndex();
    edit.queue = {{comm, 1, 4, {}, tr("读取 COB-ID")},
                  {comm, 2, 1, {}, tr("读取传输类型")},
                  {comm, 5, 2, {}, tr("读取事件定时器")},
                  {map, 0, 1, {}, tr("读取映射数量")}};
    accessPdoConfiguration();
}

void CanopenClient::queuePdoConfigurationWrites()
{
    auto &edit = *m_pdoEdit;
    const auto &original = *m_pdoOriginal;
    const auto &desired = edit.desired;
    const auto comm = editCommunicationIndex();
    const auto map = editMappingIndex();
    const auto add = [&edit](quint16 index, quint8 subindex, const QByteArray &bytes, const QString &label)
    {
        edit.queue.append({index, subindex, 0, bytes, label});
    };
    edit.phase = PdoEdit::Phase::Write;
    const auto oldDisabled = *original.cobId | disabledBit;
    const auto newDisabled = *desired.cobId | disabledBit;
    if (*original.cobId != oldDisabled)
        add(comm, 1, littleEndianBytes(oldDisabled), tr("禁用 PDO"));
    if (oldDisabled != newDisabled)
        add(comm, 1, littleEndianBytes(newDisabled), tr("写入新 COB-ID（保持禁用）"));
    if (desired.transmissionType != original.transmissionType)
        add(comm, 2, littleEndianBytes(*desired.transmissionType), tr("写入传输类型"));
    if (desired.eventTimerMs != original.eventTimerMs)
        add(comm, 5, littleEndianBytes(*desired.eventTimerMs), tr("写入事件定时器"));
    if (desired.mapping != original.mapping)
    {
        add(map, 0, littleEndianBytes(quint8(0)), tr("清空映射数量"));
        for (qsizetype i = 0; i < desired.mapping.size(); ++i)
            add(map, quint8(i + 1), littleEndianBytes(desired.mapping[i]), tr("写入映射条目 %1").arg(i + 1));
        if (!desired.mapping.isEmpty())
            add(map, 0, littleEndianBytes(quint8(desired.mapping.size())), tr("提交映射数量"));
    }
    if (*desired.cobId != newDisabled)
        add(comm, 1, littleEndianBytes(*desired.cobId), tr("重新启用 PDO"));
    clearPdoMappings();
    accessPdoConfiguration();
}

void CanopenClient::accessPdoConfiguration()
{
    if (!m_pdoEdit)
        return;
    const auto &edit = *m_pdoEdit;
    if (edit.queue.isEmpty())
    {
        completePdoConfiguration(edit.phase);
        return;
    }
    const auto access = edit.queue.constFirst();
    m_pdoEditStatus = access.label + QStringLiteral("…");
    emit pdoConfigurationChanged();
    const bool started = access.write.isEmpty() ? beginRead(access.index, access.subindex)
                                               : beginWrite(access.index, access.subindex, access.write, false);
    if (!started)
        failPdoConfiguration(tr("%1失败：无法发起 SDO 传输").arg(access.label));
}

void CanopenClient::consumePdoConfiguration(const QByteArray &value, const QString &error, quint32 abortCode)
{
    auto &edit = *m_pdoEdit;
    const auto access = edit.queue.takeFirst();
    const bool communication = access.index == editCommunicationIndex();
    const bool optional = communication && (access.subindex == 2 || access.subindex == 5);
    const bool missing = abortCode == CO_SDO_AB_NOT_EXIST || abortCode == CO_SDO_AB_SUB_UNKNOWN;
    if (!error.isEmpty())
    {
        if (access.write.isEmpty() && optional && missing)
            accessPdoConfiguration();
        else
            failPdoConfiguration(tr("%1失败：%2").arg(access.label, error));
        return;
    }
    if (!access.write.isEmpty())
    {
        accessPdoConfiguration();
        return;
    }
    if (value.size() != access.size)
    {
        failPdoConfiguration(tr("%1失败：对象长度不符").arg(access.label));
        return;
    }

    auto &observed = edit.observed;
    if (communication)
    {
        switch (access.subindex)
        {
        case 1: observed.cobId = qFromLittleEndian<quint32>(value.constData()); break;
        case 2: observed.transmissionType = quint8(value[0]); break;
        case 5: observed.eventTimerMs = qFromLittleEndian<quint16>(value.constData()); break;
        }
    }
    else if (access.subindex == 0)
    {
        const int count = quint8(value[0]);
        if (count > maxClassicCanPayload * 8)
        {
            failPdoConfiguration(tr("读取映射数量失败：条目数超过经典 PDO 容量"));
            return;
        }
        for (int i = 1; i <= count; ++i)
            edit.queue.append({access.index, quint8(i), 4, {}, tr("读取映射条目 %1").arg(i)});
    }
    else
        observed.mapping.append(qFromLittleEndian<quint32>(value.constData()));
    accessPdoConfiguration();
}

void CanopenClient::completePdoConfiguration(PdoEdit::Phase phase)
{
    using Phase = PdoEdit::Phase;
    auto &edit = *m_pdoEdit;
    if (phase == Phase::Write)
    {
        startPdoConfigurationRead(Phase::Verify);
        return;
    }
    m_pdoObserved = edit.observed;
    m_pdoObservationComplete = true;
    if (phase == Phase::Load)
    {
        m_pdoOriginal = edit.observed;
        m_pdoEditStatus = tr("已读取设备原配置");
    }
    else if (phase == Phase::Preflight)
    {
        if (!(edit.observed == *m_pdoOriginal))
            m_pdoEditStatus = tr("设备配置已变化，请重新读取后再编辑");
        else if (edit.desired == edit.observed)
            m_pdoEditStatus = tr("配置与设备当前值一致");
        else if (m_nodeState != NodeState::PreOperational && m_nodeState != NodeState::Waiting)
            m_pdoEditStatus = tr("设备已离开预运行，未应用修改");
        else
        {
            queuePdoConfigurationWrites();
            return;
        }
    }
    else if (!edit.failure.isEmpty())
        m_pdoEditStatus = tr("%1。已读回设备当前配置。").arg(edit.failure);
    else
        m_pdoEditStatus = (edit.observed == edit.desired) ? tr("修改成功，已读回核对")
                                                        : tr("写入已确认，但读回与目标不一致");
    m_pdoEdit.reset();
    emit pdoConfigurationChanged();
}

void CanopenClient::failPdoConfiguration(const QString &error)
{
    auto &edit = *m_pdoEdit;
    using Phase = PdoEdit::Phase;
    if (edit.phase == Phase::Write)
    {
        edit.failure = error;
        startPdoConfigurationRead(Phase::Verify);
        return;
    }
    m_pdoObserved = edit.observed.cobId ? std::optional<PdoConfiguration>(edit.observed) : std::nullopt;
    m_pdoObservationComplete = false;
    m_pdoEditStatus = edit.failure.isEmpty() ? error : tr("%1。读回也未完成：%2").arg(edit.failure, error);
    m_pdoEdit.reset();
    emit pdoConfigurationChanged();
}

