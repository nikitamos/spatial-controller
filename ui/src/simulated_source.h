#pragma once

#include <QElapsedTimer>
#include <QTimer>

#include "telemetry.h"

/// Deterministic stand-in for the real device.
///
/// It lets the interface be developed and demonstrated without the daemon,
/// hardware, or the optional Qt Grpc modules. The motion follows a slow
/// Lissajous path so that every widget (position, height, orientation, trend)
/// receives plausible data.
class SimulatedTelemetrySource final : public TelemetrySource
{
    Q_OBJECT

public:
    explicit SimulatedTelemetrySource(QObject *parent = nullptr);

    void start() override;
    void stop() override;

    [[nodiscard]] QString displayName() const override;
    [[nodiscard]] int expectedPeriodMs() const override { return 20; }

private slots:
    void tick();

private:
    QTimer m_timer;
    QElapsedTimer m_clock;
    int m_ticks = 0;
};
