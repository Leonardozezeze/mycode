#ifndef CANOPENCONSOLE_H
#define CANOPENCONSOLE_H

#include "telemetry.h"

#include <QWidget>

class CanPanel;
class ProjectContext;
class WavePanel;

class CanopenConsole : public QWidget
{
    Q_OBJECT
public:
    // project 提供快捷指令的定义；按钮全部来自工程配置，代码里没有写死的指令。
    CanopenConsole(CanPanel *bus, WavePanel *wave, ProjectContext *project, QWidget *parent);

signals:
    void connectionChanged(bool connected);
    void sampleReceived(const TelemetrySample &sample);
    void sampleSourcesReset();
};

#endif
