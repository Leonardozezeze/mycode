#ifndef CANOPENCLIENT_H
#define CANOPENCLIENT_H

#include <QByteArray>
#include <QDateTime>
#include <QElapsedTimer>
#include <QList>
#include <QMap>
#include <QObject>
#include <QTimer>
#include <functional>
#include <memory>
#include <optional>

class CanopenClient : public QObject
{
    Q_OBJECT
public:
    enum class NodeState { Disconnected, Waiting, BootUp, PreOperational, Operational, Stopped, TimedOut };
    Q_ENUM(NodeState)
    enum class NmtCommand { Start = 1, Stop = 2, PreOperational = 128, ResetNode = 129, ResetCommunication = 130 };
    using Sender = std::function<QString(quint16 id, const QByteArray &payload)>;
    static constexpr int maxPdoNumber = 0x200;

    struct Node
    {
        NodeState state = NodeState::Waiting;
        QDateTime lastHeartbeat;
        qint64 lastHeartbeatMs = 0;
    };
    struct Emergency
    {
        QDateTime receivedAt;
        quint8 nodeId;
        quint16 code;
        quint8 errorRegister;
        QByteArray manufacturerData;
    };
    struct PdoField
    {
        quint16 index;
        quint8 subindex;
        int offset;
        int bits;
    };
    struct Pdo
    {
        quint16 cobId = 0;
        int bits = 0;
        QList<PdoField> fields;
        std::optional<quint8> transmissionType;
        std::optional<quint16> eventTimerMs;
        QString status;
        quint64 frameCount = 0;
        QByteArray payload;
        quint64 rawValue(const PdoField &field) const;
        QByteArray packValues(const QList<quint64> &values) const;
        QString parametersText() const;
    };
    struct PdoConfiguration
    {
        std::optional<quint32> cobId;
        std::optional<quint8> transmissionType;
        std::optional<quint16> eventTimerMs;
        QList<quint32> mapping;
        bool operator==(const PdoConfiguration &other) const;
    };

    explicit CanopenClient(Sender sender, QObject *parent = nullptr);
    ~CanopenClient() override;

    bool start(quint8 nodeId, quint16 heartbeatTimeoutMs = 3000);
    void stop();
    bool selectNode(quint8 nodeId);
    bool canSelectNode() const { return !m_reading && !m_writing && !m_pdoRead && !m_pdoEdit && !m_nmtRequest; }
    const QMap<quint8, Node> &nodes() const { return m_nodes; }
    NodeState nodeState() const { return m_nodeState; }
    QString sendNmt(NmtCommand command);
    const QList<Emergency> &emergencies() const { return m_emergencies; }
    void clearEmergencies();
    bool readObject(quint16 index, quint8 subindex);
    bool writeObject(quint16 index, quint8 subindex, const QByteArray &value);
    bool readPdoMappings(int number = 0);
    bool readRpdoMappings(int number = 0);
    bool canSendRpdo() const;
    QString sendRpdo(int number, const QList<quint64> &values);
    QString sendSync();
    QString startPeriodicSync(int periodMs, int overflow);
    void stopPeriodicSync();
    bool periodicSyncRunning() const { return m_syncTimer.isActive(); }
    bool readPdoConfiguration(bool receive, int number);
    QString applyPdoConfiguration(const PdoConfiguration &desired);
    bool canApplyPdoConfiguration() const;
    const std::optional<PdoConfiguration> &originalPdoConfiguration() const { return m_pdoOriginal; }
    const std::optional<PdoConfiguration> &observedPdoConfiguration() const { return m_pdoObserved; }
    bool pdoObservationComplete() const { return m_pdoObservationComplete; }
    QString pdoConfigurationStatus() const { return m_pdoEditStatus; }
    bool canReadSdo() const { return m_stack && canSelectNode(); }
    bool readingPdoMappings() const { return m_pdoRead && !m_pdoRead->receive; }
    bool readingRpdoMappings() const { return m_pdoRead && m_pdoRead->receive; }
    const QMap<int, Pdo> &pdos() const { return m_pdos; }
    const QString &pdoReadError() const { return m_pdoReadError; }
    const QMap<int, Pdo> &rpdos() const { return m_rpdos; }
    const QString &rpdoReadError() const { return m_rpdoReadError; }
    void receiveFrame(quint32 id, const QByteArray &payload);

signals:
    void nodeStateChanged(NodeState state);
    void readFinished(const QByteArray &value, const QString &error);
    void writeFinished(const QString &error);
    void pdoMappingsChanged();
    void tpdoReceived(int offset);
    void rpdoMappingsChanged();
    void pdoConfigurationChanged();
    void syncStatusChanged(const QString &message);
    void nmtFeedback(const QString &message);
    void emergencyReceived();
    void emergenciesCleared();

private:
    struct Stack;
    struct PdoRead
    {
        enum class Step { CobId, Count, Mapping, Transmission, EventTimer };
        bool receive = false; // RPDO, as seen by the selected device
        bool discover = false;
        int number = 0;
        int lastNumber = 0;
        Step step = Step::CobId;
        int subindex = 1;
        int count = 0;
        Pdo pdo;
    };
    struct NmtRequest
    {
        NodeState expected;
        qint64 deadlineMs;
    };
    struct PdoAccess
    {
        quint16 index;
        quint8 subindex;
        int size;
        QByteArray write;
        QString label;
    };
    struct PdoEdit
    {
        enum class Phase { Load, Preflight, Write, Verify };
        Phase phase = Phase::Load;
        PdoConfiguration desired;
        PdoConfiguration observed;
        QList<PdoAccess> queue;
        QString failure;
    };
    void setNodeState(NodeState state);
    void processHeartbeat(quint32 elapsedUs);
    void finishNmt(const QString &message);
    void processSdo(quint32 elapsedUs);
    bool beginRead(quint16 index, quint8 subindex);
    bool beginWrite(quint16 index, quint8 subindex, const QByteArray &value, bool invalidateMappings);
    void startPdoConfigurationRead(PdoEdit::Phase phase);
    void queuePdoConfigurationWrites();
    void accessPdoConfiguration();
    void consumePdoConfiguration(const QByteArray &value, const QString &error, quint32 abortCode);
    void completePdoConfiguration(PdoEdit::Phase phase);
    void failPdoConfiguration(const QString &error);
    void resetPdoConfiguration(const QString &reason = {});
    quint16 editCommunicationIndex() const;
    quint16 editMappingIndex() const;
    void stopSync(const QString &reason);
    bool startPdoRead(bool receive, int number);
    void readNextPdoEntry();
    void consumePdoEntry(const QByteArray &value, const QString &error, quint32 abortCode);
    void finishPdo(const QString &status = {}, bool missing = false);
    void finishPdoRead(const QString &error = {});
    void clearPdoMappings();
    bool consumePdoFrame(quint32 id, const QByteArray &payload);

    Sender m_sender;
    std::unique_ptr<Stack> m_stack;
    QTimer m_timer;
    QTimer m_syncTimer;
    QElapsedTimer m_heartbeatClock;
    QElapsedTimer m_connectionClock;
    QElapsedTimer m_sdoClock;
    NodeState m_nodeState = NodeState::Disconnected;
    quint16 m_heartbeatTimeoutMs = 0;
    QMap<quint8, Node> m_nodes;
    std::optional<NmtRequest> m_nmtRequest;
    QList<Emergency> m_emergencies;
    bool m_reading = false;
    bool m_writing = false;
    QMap<int, Pdo> m_pdos; // zero-based offsets into the TPDO object dictionary ranges
    QString m_pdoReadError;
    QMap<int, Pdo> m_rpdos;
    QString m_rpdoReadError;
    std::optional<PdoRead> m_pdoRead;
    std::optional<PdoEdit> m_pdoEdit;
    bool m_editReceive = false;
    int m_editNumber = 0;
    std::optional<PdoConfiguration> m_pdoOriginal;
    std::optional<PdoConfiguration> m_pdoObserved;
    bool m_pdoObservationComplete = false;
    QString m_pdoEditStatus;
    int m_syncOverflow = 0;
    int m_syncCounter = 0;
    qint64 m_lastExternalSyncMs = -1;
};

#endif
