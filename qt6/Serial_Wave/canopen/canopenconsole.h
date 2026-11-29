#ifndef CANOPENCONSOLE_H
#define CANOPENCONSOLE_H

#include "telemetry.h"

#include <QWidget>

class CanPanel;
class WavePanel;

class CanopenConsole : public QWidget
{
    Q_OBJECT
public:
    CanopenConsole(CanPanel *bus, WavePanel *wave, QWidget *parent);

signals:
    void connectionChanged(bool connected);
    void sampleReceived(const TelemetrySample &sample);
    void sampleSourcesReset();
};

#endif
