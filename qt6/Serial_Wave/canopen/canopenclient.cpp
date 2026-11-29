#include "canopenclient.h"
#include "canframe.h"

#define OD_DEFINITION
#include "301/CO_HBconsumer.h"
#include "301/CO_SDOclient.h"
#undef OD_DEFINITION

#include <QSysInfo>
#include <QtEndian>
#include <algorithm>
#include <cstring>
#include <limits>
#include <utility>

static_assert(QSysInfo::ByteOrder == QSysInfo::LittleEndian);

namespace
{
constexpr uint16_t remoteFrameFlag = 0x800;
constexpr quint16 sdoTimeoutMs = 1000;
constexpr int maxNodeId = 127;
constexpr int nmtConfirmationMs = 3000;
constexpr int maxEmergencies = 500;

struct CanTransport
{
    const CanopenClient::Sender &send;
    QString error;
};

quint32 elapsedMicroseconds(QElapsedTimer &clock)
{
    const auto microseconds = clock.nsecsElapsed() / 1000;
    clock.start();
    constexpr qint64 maxTimeoutUs = qint64(std::numeric_limits<quint16>::max()) * 1000;
    return quint32(std::min(microseconds, maxTimeoutUs));
}

QString sdoAbortReason(CO_SDO_abortCode_t code)
{
    switch (code)
    {
    case CO_SDO_AB_READONLY: return CanopenClient::tr("对象只读");
    case CO_SDO_AB_WRITEONLY: return CanopenClient::tr("对象只写");
    case CO_SDO_AB_NOT_EXIST: return CanopenClient::tr("对象不存在");
    case CO_SDO_AB_SUB_UNKNOWN: return CanopenClient::tr("子索引不存在");
    case CO_SDO_AB_TYPE_MISMATCH: return CanopenClient::tr("数据类型或长度不符");
    case CO_SDO_AB_DATA_LONG: return CanopenClient::tr("数据过长");
    case CO_SDO_AB_DATA_SHORT: return CanopenClient::tr("数据过短");
    case CO_SDO_AB_INVALID_VALUE:
    case CO_SDO_AB_VALUE_HIGH:
    case CO_SDO_AB_VALUE_LOW: return CanopenClient::tr("数值不在允许范围内");
    default: return {};
    }
}
}

CO_ReturnError_t CO_CANrxBufferInit(CO_CANmodule_t *module, uint16_t index, uint16_t ident,
                                   uint16_t mask, bool_t rtr, void *object,
                                   void (*callback)(void *, void *))
{
    if (index >= module->rxSize || !object || !callback)
        return CO_ERROR_ILLEGAL_ARGUMENT;
    const auto frameId = uint16_t((ident & maxStandardCanId) | (rtr ? remoteFrameFlag : 0));
    module->rxArray[index] = {frameId, uint16_t((mask & maxStandardCanId) | remoteFrameFlag), object, callback};
    return CO_ERROR_NO;
}

CO_CANtx_t *CO_CANtxBufferInit(CO_CANmodule_t *module, uint16_t index, uint16_t ident,
                              bool_t rtr, uint8_t size, bool_t syncFlag)
{
    if (index >= module->txSize || size > maxClassicCanPayload || rtr || syncFlag)
        return nullptr;
    auto &buffer = module->txArray[index];
    buffer = {uint16_t(ident & maxStandardCanId), size, {}, false, false};
    return &buffer;
}

CO_ReturnError_t CO_CANsend(CO_CANmodule_t *module, CO_CANtx_t *buffer)
{
    if (!module->CANnormal || !buffer)
        return CO_ERROR_TX_UNCONFIGURED;
    auto &transport = *static_cast<CanTransport *>(module->CANptr);
    transport.error = transport.send(buffer->ident, QByteArray(
        reinterpret_cast<const char *>(buffer->data), buffer->DLC));
    return transport.error.isEmpty() ? CO_ERROR_NO : CO_ERROR_TX_OVERFLOW;
}

void CO_CANmodule_process(CO_CANmodule_t *) {}

struct CanopenClient::Stack
{
    Stack(const Sender &sender, quint8 node, quint16 heartbeatTimeoutMs)
        : transport{sender, {}}, requestId(CO_CAN_ID_SDO_CLI + node), responseId(CO_CAN_ID_SDO_SRV + node),
          nodeId(node)
    {
        for (int i = 0; i < maxNodeId; ++i)
            heartbeatConfig[i] = (quint32(i + 1) << 16) | heartbeatTimeoutMs;
    }

    bool initialize()
    {
        // Local object entries configure the client services. No local node is advertised.
        return CO_EM_init(&emergency, &bus, &errorRegisterEntry, 0, nullptr) == CO_ERROR_NO
            && CO_HBconsumer_init(&heartbeat, &emergency, monitoredNodes, maxNodeId, &heartbeatEntry, &bus, 0, nullptr)
                == CO_ERROR_NO
            && CO_SDOclient_init(&sdo, nullptr, &sdoEntry, 0, &bus, maxNodeId, &bus, 0, nullptr) == CO_ERROR_NO;
    }

    bool selectNode(quint8 node)
    {
        const quint32 request = CO_CAN_ID_SDO_CLI + node;
        const quint32 response = CO_CAN_ID_SDO_SRV + node;
        if (CO_SDOclient_setup(&sdo, request, response, node) != CO_SDO_RT_ok_communicationEnd)
            return false;
        nodeId = node;
        requestId = request;
        responseId = response;
        return true;
    }

    void receive(int slot, quint32 id, const QByteArray &payload)
    {
        CanopenRxFrame frame{uint16_t(id), uint8_t(payload.size()), {}};
        if (!payload.isEmpty())
            std::memcpy(frame.data, payload.constData(), size_t(payload.size()));
        const auto &buffer = rx[slot];
        if (buffer.CANrx_callback && ((frame.ident ^ buffer.ident) & buffer.mask) == 0)
            buffer.CANrx_callback(buffer.object, &frame);
    }

    CanTransport transport;
    CO_CANrx_t rx[maxNodeId + 1]{};
    CO_CANtx_t tx[1]{};
    CO_CANmodule_t bus{&transport, rx, tx, maxNodeId + 1, 1, 0, true};
    CO_EM_t emergency{};
    CO_HBconsumer_t heartbeat{};
    CO_HBconsNode_t monitoredNodes[maxNodeId]{};
    CO_SDOclient_t sdo{};

    quint8 errorRegister = 0;
    quint8 heartbeatEntries = maxNodeId;
    quint32 heartbeatConfig[maxNodeId]{};
    quint8 sdoEntries = 3;
    quint32 requestId;
    quint32 responseId;
    quint8 nodeId;
    OD_obj_var_t errorRegisterObject{&errorRegister, ODA_SDO_R, 1};
    OD_obj_array_t heartbeatObject{&heartbeatEntries, heartbeatConfig, ODA_SDO_R, ODA_SDO_RW, 4, 4};
    OD_obj_record_t sdoObject[4]{
        {&sdoEntries, 0, ODA_SDO_R, 1},
        {&requestId, 1, ODA_SDO_RW, 4},
        {&responseId, 2, ODA_SDO_RW, 4},
        {&nodeId, 3, ODA_SDO_RW, 1}
    };
    OD_entry_t errorRegisterEntry{0x1001, 1, ODT_VAR, &errorRegisterObject, nullptr};
    OD_entry_t heartbeatEntry{0x1016, maxNodeId + 1, ODT_ARR, &heartbeatObject, nullptr};
    OD_entry_t sdoEntry{0x1280, 4, ODT_REC, sdoObject, nullptr};
};

CanopenClient::CanopenClient(Sender sender, QObject *parent)
    : QObject(parent), m_sender(std::move(sender))
{
    m_timer.setInterval(20);
    connect(&m_timer, &QTimer::timeout, this, [this]
    {
        processHeartbeat(elapsedMicroseconds(m_heartbeatClock));
        if (m_reading || m_writing)
            processSdo(elapsedMicroseconds(m_sdoClock));
        if (m_nmtRequest && m_connectionClock.elapsed() >= m_nmtRequest->deadlineMs)
            finishNmt(tr("等待节点确认超时"));
    });
    m_syncTimer.setTimerType(Qt::PreciseTimer);
    connect(&m_syncTimer, &QTimer::timeout, this, [this]
    {
        QByteArray payload;
        if (m_syncOverflow)
        {
            m_syncCounter = m_syncCounter == m_syncOverflow ? 1 : m_syncCounter + 1;
            payload.append(char(m_syncCounter));
        }
        const auto error = m_sender(CO_CAN_ID_SYNC, payload);
        if (!error.isEmpty())
            stopSync(tr("周期 SYNC 发送失败：%1").arg(error));
    });
}

CanopenClient::~CanopenClient() = default;

bool CanopenClient::start(quint8 nodeId, quint16 heartbeatTimeoutMs)
{
    if (m_stack || !m_sender || nodeId < 1 || nodeId > maxNodeId || heartbeatTimeoutMs == 0)
        return false;
    auto stack = std::make_unique<Stack>(m_sender, nodeId, heartbeatTimeoutMs);
    if (!stack->initialize())
        return false;
    m_stack = std::move(stack);
    m_heartbeatTimeoutMs = heartbeatTimeoutMs;
    m_connectionClock.start();
    m_lastExternalSyncMs = -1;
    CO_HBconsumer_process(&m_stack->heartbeat, true, 0, nullptr);
    m_heartbeatClock.start();
    m_timer.start();
    resetPdoConfiguration();
    setNodeState(NodeState::Waiting);
    return true;
}

void CanopenClient::stop()
{
    m_timer.stop();
    stopSync(tr("总线已断开，周期 SYNC 已停止"));
    const bool wasManualRead = m_reading && !m_pdoRead && !m_pdoEdit;
    const bool wasWriting = m_writing && !m_pdoEdit;
    m_stack.reset();
    m_reading = m_writing = false;
    m_nodes.clear();
    m_nmtRequest.reset();
    clearPdoMappings();
    resetPdoConfiguration(tr("总线已断开，设备当前配置无法确认"));
    setNodeState(NodeState::Disconnected);
    if (wasManualRead)
        emit readFinished({}, tr("总线已断开"));
    if (wasWriting)
        emit writeFinished(tr("总线已断开，写入结果未知"));
}

bool CanopenClient::selectNode(quint8 nodeId)
{
    if (!m_stack || !canSelectNode() || nodeId < 1 || nodeId > maxNodeId)
        return false;
    if (nodeId == m_stack->nodeId)
        return true;
    if (!m_stack->selectNode(nodeId))
        return false;
    clearPdoMappings();
    resetPdoConfiguration();
    setNodeState(m_nodes.value(nodeId).state);
    return true;
}

QString CanopenClient::sendNmt(NmtCommand command)
{
    if (!canReadSdo())
        return tr("总线未连接或已有操作进行中");
    NodeState expected;
    switch (command)
    {
    case NmtCommand::Start: expected = NodeState::Operational; break;
    case NmtCommand::Stop: expected = NodeState::Stopped; break;
    case NmtCommand::PreOperational: expected = NodeState::PreOperational; break;
    case NmtCommand::ResetNode:
    case NmtCommand::ResetCommunication:
        expected = NodeState::BootUp;
        break;
    default: return tr("未知 NMT 命令");
    }

    const char payload[] = {char(command), char(m_stack->nodeId)};
    const auto error = m_sender(CO_CAN_ID_NMT_SERVICE, QByteArray(payload, sizeof(payload)));
    if (!error.isEmpty())
        return error;
    m_nmtRequest = NmtRequest{expected, m_connectionClock.elapsed() + nmtConfirmationMs};
    emit nmtFeedback(tr("已发送至节点 %1，等待节点确认").arg(formatCanopenNodeId(m_stack->nodeId)));
    return {};
}

void CanopenClient::finishNmt(const QString &message)
{
    m_nmtRequest.reset();
    emit nmtFeedback(message);
}

void CanopenClient::clearEmergencies()
{
    m_emergencies.clear();
    emit emergenciesCleared();
}

void CanopenClient::clearPdoMappings()
{
    if (m_pdoRead && m_stack)
    {
        CO_SDOclientClose(&m_stack->sdo);
        m_reading = false;
    }
    m_pdoRead.reset();
    m_pdos.clear();
    m_pdoReadError.clear();
    m_rpdos.clear();
    m_rpdoReadError.clear();
    emit pdoMappingsChanged();
    emit rpdoMappingsChanged();
}

void CanopenClient::resetPdoConfiguration(const QString &reason)
{
    const bool interrupted = !reason.isEmpty() && m_pdoEdit.has_value();
    const auto failure = interrupted ? m_pdoEdit->failure : QString{};
    if (m_pdoEdit && m_stack && (m_reading || m_writing))
    {
        CO_SDOclientClose(&m_stack->sdo);
        m_reading = m_writing = false;
    }
    m_pdoEdit.reset();
    if (!interrupted)
        m_pdoOriginal.reset();
    m_pdoObserved.reset();
    m_pdoObservationComplete = false;
    m_pdoEditStatus = interrupted ? tr("%1。中断步骤：%2").arg(reason, m_pdoEditStatus) : reason;
    if (!failure.isEmpty())
        m_pdoEditStatus = tr("%1。%2").arg(failure, m_pdoEditStatus);
    emit pdoConfigurationChanged();
}

bool CanopenClient::readObject(quint16 index, quint8 subindex)
{
    return canReadSdo() && beginRead(index, subindex);
}

bool CanopenClient::writeObject(quint16 index, quint8 subindex, const QByteArray &value)
{
    return canReadSdo() && beginWrite(index, subindex, value, true);
}

bool CanopenClient::beginWrite(quint16 index, quint8 subindex, const QByteArray &value, bool invalidateMappings)
{
    if (!m_stack || m_reading || m_writing || value.isEmpty() || value.size() > 4)
        return false;
    auto &sdo = m_stack->sdo;
    m_stack->transport.error.clear();
    const auto size = size_t(value.size());
    if (CO_SDOclientDownloadInitiate(&sdo, index, subindex, size, sdoTimeoutMs, false)
        != CO_SDO_RT_ok_communicationEnd)
        return false;
    if (CO_SDOclientDownloadBufWrite(&sdo, reinterpret_cast<const uint8_t *>(value.constData()), size) != size)
    {
        CO_SDOclientClose(&sdo);
        return false;
    }
    m_writing = true;
    // A mapping download can take effect before its acknowledgement reaches the client.
    if (invalidateMappings && index >= 0x1400 && index <= 0x1BFF)
    {
        clearPdoMappings();
        resetPdoConfiguration();
    }
    m_sdoClock.start();
    processSdo(0);
    return true;
}

QString CanopenClient::sendSync()
{
    if (periodicSyncRunning())
        return tr("请先停止周期 SYNC");
    if (!canReadSdo())
        return tr("总线未连接或已有操作进行中");
    return m_sender(CO_CAN_ID_SYNC, {});
}

QString CanopenClient::startPeriodicSync(int periodMs, int overflow)
{
    if (!canReadSdo() || periodicSyncRunning())
        return tr("总线未就绪或周期 SYNC 已在运行");
    if (periodMs < 1 || periodMs > 60000 || (overflow != 0 && (overflow < 2 || overflow > 240)))
        return tr("周期须为 1～60000 ms，计数上限须为 0 或 2～240");
    if (m_lastExternalSyncMs >= 0 && m_connectionClock.elapsed() - m_lastExternalSyncMs < qMax(1000, periodMs * 2))
        return tr("总线上近期已收到 SYNC，请确认生产者");
    m_syncOverflow = overflow;
    m_syncCounter = 0;
    m_syncTimer.start(periodMs);
    emit syncStatusChanged(tr("周期 SYNC 运行中 · %1 ms").arg(periodMs));
    return {};
}

void CanopenClient::stopPeriodicSync()
{
    stopSync(tr("周期 SYNC 已停止"));
}

void CanopenClient::stopSync(const QString &reason)
{
    if (!periodicSyncRunning())
        return;
    m_syncTimer.stop();
    emit syncStatusChanged(reason);
}

bool CanopenClient::beginRead(quint16 index, quint8 subindex)
{
    if (!m_stack || m_reading || m_writing)
        return false;
    m_stack->transport.error.clear();
    const auto result = CO_SDOclientUploadInitiate(&m_stack->sdo, index, subindex, sdoTimeoutMs, false);
    if (result != CO_SDO_RT_ok_communicationEnd)
        return false;
    m_reading = true;
    m_sdoClock.start();
    processSdo(0);
    return true;
}

void CanopenClient::receiveFrame(quint32 id, const QByteArray &payload)
{
    if (!m_stack)
        return;
    if (id == CO_CAN_ID_SYNC && payload.size() <= 1)
    {
        m_lastExternalSyncMs = m_connectionClock.elapsed();
        stopSync(tr("检测到其他 SYNC 生产者，周期发送已停止"));
        return;
    }
    if (id > CO_CAN_ID_HEARTBEAT && id <= CO_CAN_ID_HEARTBEAT + maxNodeId && payload.size() == 1)
    {
        const auto state = quint8(payload[0]);
        if (state == CO_NMT_INITIALIZING || state == CO_NMT_PRE_OPERATIONAL ||
            state == CO_NMT_OPERATIONAL || state == CO_NMT_STOPPED)
        {
            const auto nodeId = quint8(id - CO_CAN_ID_HEARTBEAT);
            auto &node = m_nodes[nodeId];
            node.lastHeartbeat = QDateTime::currentDateTime();
            node.lastHeartbeatMs = m_connectionClock.elapsed();
            const bool selected = nodeId == m_stack->nodeId;
            const bool interruptedEdit = selected && state == CO_NMT_INITIALIZING && m_pdoEdit;
            const bool interruptedWrite = selected && state == CO_NMT_INITIALIZING && m_writing && !interruptedEdit;
            if (selected && state == CO_NMT_INITIALIZING && (m_pdoEdit || m_pdoOriginal || m_pdoObserved))
                resetPdoConfiguration(tr("节点已重启，设备当前配置需要重新读取"));
            if (interruptedWrite)
            {
                CO_SDOclientClose(&m_stack->sdo);
                m_writing = false;
            }
            if (selected && state == CO_NMT_INITIALIZING)
                clearPdoMappings();
            m_stack->receive(nodeId - 1, id, payload);
            processHeartbeat(elapsedMicroseconds(m_heartbeatClock));
            if (selected && m_nmtRequest && node.state == m_nmtRequest->expected)
                finishNmt(m_connectionClock.elapsed() <= m_nmtRequest->deadlineMs
                    ? tr("节点 %1 已确认").arg(formatCanopenNodeId(nodeId)) : tr("等待节点确认超时"));
            if (interruptedWrite)
                emit writeFinished(tr("节点已重启，写入结果未知"));
        }
    }
    else if ((m_reading || m_writing) && id == m_stack->responseId && payload.size() == maxClassicCanPayload)
    {
        const auto &sdo = m_stack->sdo;
        const auto command = quint8(payload[0]);
        const bool expectedCommand = command == 0x80 || (m_writing ? command == 0x60 : (command & 0xE0) == 0x40);
        if (expectedCommand && qFromLittleEndian<quint16>(payload.constData() + 1) == sdo.index &&
            quint8(payload[3]) == sdo.subIndex)
        {
            m_stack->receive(maxNodeId, id, payload);
            processSdo(elapsedMicroseconds(m_sdoClock));
        }
    }
    else if (!consumePdoFrame(id, payload) && id > CO_CAN_ID_EMERGENCY &&
             id <= CO_CAN_ID_EMERGENCY + maxNodeId && payload.size() == maxClassicCanPayload)
    {
        if (m_emergencies.size() == maxEmergencies)
            m_emergencies.removeFirst();
        m_emergencies.append({QDateTime::currentDateTime(), quint8(id - CO_CAN_ID_EMERGENCY),
                             qFromLittleEndian<quint16>(payload.constData()), quint8(payload[2]), payload.mid(3)});
        emit emergencyReceived();
    }
}

void CanopenClient::processHeartbeat(quint32 elapsedUs)
{
    CO_HBconsumer_process(&m_stack->heartbeat, true, elapsedUs, nullptr);
    const auto now = m_connectionClock.elapsed();
    for (auto it = m_nodes.begin(); it != m_nodes.end(); ++it)
    {
        const auto &heartbeat = m_stack->monitoredNodes[it.key() - 1];
        auto &node = it.value();
        if (heartbeat.HBstate == CO_HBconsumer_TIMEOUT || now - node.lastHeartbeatMs >= m_heartbeatTimeoutMs)
        {
            node.state = NodeState::TimedOut;
            continue;
        }
        switch (heartbeat.NMTstate)
        {
        case CO_NMT_INITIALIZING: node.state = NodeState::BootUp; break;
        case CO_NMT_PRE_OPERATIONAL: node.state = NodeState::PreOperational; break;
        case CO_NMT_OPERATIONAL: node.state = NodeState::Operational; break;
        case CO_NMT_STOPPED: node.state = NodeState::Stopped; break;
        default: node.state = NodeState::Waiting; break;
        }
    }
    setNodeState(m_nodes.value(m_stack->nodeId).state);
}

void CanopenClient::processSdo(quint32 elapsedUs)
{
    CO_SDO_abortCode_t abort = CO_SDO_AB_NONE;
    const bool writing = m_writing;
    const auto result = writing
        ? CO_SDOclientDownload(&m_stack->sdo, elapsedUs, false, false, &abort, nullptr, nullptr)
        : CO_SDOclientUpload(&m_stack->sdo, elapsedUs, false, &abort, nullptr, nullptr, nullptr);
    const auto sendError = std::exchange(m_stack->transport.error, {});
    if (result > 0 && sendError.isEmpty())
        return;

    QByteArray value;
    QString error;
    if (abort == CO_SDO_AB_TIMEOUT)
        error = writing ? tr("SDO 写入超时，写入结果未知") : tr("SDO 读取超时");
    else if (!sendError.isEmpty())
        error = tr("SDO 帧发送失败：%1").arg(sendError);
    else if (result == CO_SDO_RT_ok_communicationEnd)
    {
        if (!writing)
        {
            uint8_t data[4]{};
            const auto size = CO_SDOclientUploadBufRead(&m_stack->sdo, data, sizeof(data));
            value = QByteArray(reinterpret_cast<const char *>(data), qsizetype(size));
        }
    }
    else
    {
        const auto code = QString::number(quint32(abort), 16).rightJustified(8, QLatin1Char('0')).toUpper();
        error = writing ? tr("SDO 写入中止（0x%1）").arg(code) : tr("SDO 读取中止（0x%1）").arg(code);
        const auto reason = sdoAbortReason(abort);
        if (!reason.isEmpty())
            error += QStringLiteral(" · ") + reason;
    }
    CO_SDOclientClose(&m_stack->sdo);
    m_reading = m_writing = false;
    if (m_pdoEdit)
        consumePdoConfiguration(value, error, quint32(abort));
    else if (writing)
        emit writeFinished(error);
    else if (m_pdoRead)
    {
        if (abort == CO_SDO_AB_TIMEOUT || !sendError.isEmpty())
            finishPdoRead(error);
        else
            consumePdoEntry(value, error, quint32(abort));
    }
    else
        emit readFinished(value, error);
}

void CanopenClient::setNodeState(NodeState state)
{
    if (m_nodeState == state)
        return;
    m_nodeState = state;
    if (state == NodeState::TimedOut)
    {
        for (auto &pdo : m_pdos)
            pdo.payload.clear();
    }
    emit nodeStateChanged(state);
}
