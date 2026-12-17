#include "simulated_source.h"

#include <QtMath>

#include <iterator>

namespace {

constexpr int kPeriodMs = 20; // 50 Hz, close to the real report rate.

struct SimulatedLog {
    int severity;
    const char *origin;
    const char *content;
};

// A small scripted log so the log view shows every severity without waiting
// for a real fault.
constexpr SimulatedLog kScriptedLogs[] = {
    {2, "sim", "position zero captured: bias=[0.01, -0.02, 0.00]"},
    {2, "sim", "hall array ok: suspect=0x0 saturated=0x0 verified=true"},
    {1, "sim", "raw=[2010, 2085, 1978, 2033, 2044] feat=[0.21, -0.34, 0.11]"},
    {3, "sim", "hall array degraded: mask=0x04; position held"},
    {2, "sim", "hall array recovered: all five sensors available"},
    {4, "sim", "usb report dropped: host not ready"},
};

} // namespace

SimulatedTelemetrySource::SimulatedTelemetrySource(QObject *parent)
    : TelemetrySource(parent)
{
    connect(&m_timer, &QTimer::timeout, this, &SimulatedTelemetrySource::tick);
}

void SimulatedTelemetrySource::start()
{
    m_clock.restart();
    m_ticks = 0;
    m_timer.start(kPeriodMs);

    emit connectionChanged(true, QStringLiteral("simulated telemetry · 50 Hz"));
    emit logReceived({QStringLiteral("t=0ms"), QStringLiteral("sim"),
                      QStringLiteral("simulated controller ready"), 2});

    PositionHealthSample health;
    health.state = PositionHealthState::Running;
    health.verified = true;
    emit healthReceived(health);
}

void SimulatedTelemetrySource::stop()
{
    m_timer.stop();
    emit connectionChanged(false, QStringLiteral("simulator stopped"));
}

QString SimulatedTelemetrySource::displayName() const
{
    return QStringLiteral("Simulator");
}

void SimulatedTelemetrySource::tick()
{
    const double t = m_clock.elapsed() / 1000.0;

    // Lissajous motion in the X/Y plane plus a slower vertical component.
    PositionSample position;
    position.x = 0.58 * qSin(t * 0.80);
    position.y = 0.46 * qSin(t * 1.13 + 1.2);
    position.z = 0.42 * qSin(t * 0.47 + 0.4);

    // Absolute orientation in degrees, already wrapped to (-180, 180].
    RotationSample rotation;
    rotation.x = 28.0 * qSin(t * 0.71 + 0.3); // pitch
    rotation.y = 36.0 * qSin(t * 0.53);       // yaw
    rotation.z = 48.0 * qSin(t * 0.39 + 0.8); // roll

    emit positionReceived(position);
    emit rotationReceived(rotation);

    // One log line per second, rotating through the scripted set.
    if (++m_ticks % 50 == 0) {
        const auto &entry = kScriptedLogs[(m_ticks / 50) % std::size(kScriptedLogs)];
        emit logReceived({QStringLiteral("t=%1ms").arg(m_clock.elapsed()),
                          QString::fromLatin1(entry.origin),
                          QString::fromLatin1(entry.content), entry.severity});

        PositionHealthSample health;
        health.state = PositionHealthState::Running;
        health.verified = true;
        emit healthReceived(health);
    }
}
