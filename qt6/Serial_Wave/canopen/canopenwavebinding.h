#ifndef CANOPENWAVEBINDING_H
#define CANOPENWAVEBINDING_H

#include "canopenclient.h"
#include "telemetry.h"

#include <QWidget>

class CanopenTpdoTypes;
class QLabel;
class QPushButton;
class WavePanel;

class CanopenWaveBinding : public QWidget
{
    Q_OBJECT
public:
    CanopenWaveBinding(CanopenClient *client, CanopenTpdoTypes *types, WavePanel *wave,
                       quint8 node, QWidget *parent);
    void setTargetNode(quint8 node);

signals:
    void sampleReceived(const TelemetrySample &sample);
    void sourcesReset();

private:
    struct Source
    {
        int pdo = -1;
        CanopenClient::PdoField field{};
        quint16 dataType = 0;
        bool matchesField(const CanopenClient::PdoField &other) const;
        bool operator==(const Source &other) const;
    };
    struct Binding
    {
        Source source;
        double scale = 1.0;
    };
    using Bindings = std::array<Binding, waveformChannelCount>;

    QList<Source> availableSources() const;
    void refresh();
    void editBindings();
    void receiveFrame(int offset);

    CanopenClient *m_client;
    CanopenTpdoTypes *m_types;
    WavePanel *m_wave;
    quint8 m_node;
    quint8 m_recordingNode = 0;
    QMap<quint8, Bindings> m_bindings;
    QPushButton *m_edit;
    QLabel *m_status;
};

#endif
