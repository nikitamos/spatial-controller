#pragma once

#include <QMetaType>
#include <QObject>
#include <QString>

/// One position report from the device, normalized to [-1, 1].
///
/// The daemon forwards the raw `i16` HID fields as `int32`; both real and
/// simulated sources divide them by the full-scale value so the widgets never
/// have to care about the wire format.
struct PositionSample {
    double x = 0.0;
    double y = 0.0;
    double z = 0.0;
};

/// One orientation sample, absolute Euler angles in degrees.
///
/// The orientation module reports relative Euler-degree increments; sources
/// integrate them into absolute angles wrapped to `(-180, 180]`.
struct RotationSample {
    double x = 0.0;
    double y = 0.0;
    double z = 0.0;
};

/// Overall health of the five-sensor position module.
///
/// Values match `daemon.proto`'s `PositionSystemState`.
enum class PositionHealthState {
    Unspecified = 0,
    Init = 1,
    Running = 2,
    Degraded = 3,
    Failed = 4,
};

/// One position-module health report.
///
/// Sensor masks use bit `i` for Hall sensor `i` (D1 = bit 0 .. D5 = bit 4).
struct PositionHealthSample {
    PositionHealthState state = PositionHealthState::Unspecified;
    quint32 faultMask = 0;
    quint32 suspectMask = 0;
    quint32 saturatedMask = 0;
    quint32 sustainedSaturationMask = 0;
    bool verified = false;

    bool operator==(const PositionHealthSample &) const = default;
};

/// A daemon log line.
struct LogLine {
    QString timestamp;
    QString origin;
    QString content;
    int severity = 2; // matches daemon.proto LogSeverity: 0 trace .. 4 error
};

Q_DECLARE_METATYPE(PositionSample)
Q_DECLARE_METATYPE(RotationSample)
Q_DECLARE_METATYPE(PositionHealthSample)
Q_DECLARE_METATYPE(LogLine)

/// Abstract source of device telemetry.
///
/// The UI only knows this interface. Three implementations are available:
/// `HidTelemetrySource` (direct `/dev/hidraw*`), `SimulatedTelemetrySource`
/// (always built) and `GrpcTelemetrySource` (built when the Qt Grpc/Protobuf
/// modules are present).
class TelemetrySource : public QObject
{
    Q_OBJECT

public:
    explicit TelemetrySource(QObject *parent = nullptr)
        : QObject(parent)
    {
    }

    ~TelemetrySource() override = default;

    /// Begin producing data. Implementations may reconnect asynchronously.
    virtual void start() = 0;

    /// Stop producing data and release the transport.
    virtual void stop() = 0;

    /// Human readable name shown in the UI.
    [[nodiscard]] virtual QString displayName() const = 0;

    /// Nominal interval between telemetry updates in milliseconds.
    ///
    /// The UI uses it to scale its stale/lost watchdog (3x and 10x).
    [[nodiscard]] virtual int expectedPeriodMs() const { return 50; }

    /// True when this transport can trigger on-device module calibration.
    [[nodiscard]] virtual bool supportsCalibration() const { return false; }

    /// Start orientation-module calibration. Returns false if the source is
    /// not ready to issue the request.
    virtual bool calibrateOrientationModule() { return false; }

signals:
    void positionReceived(const PositionSample &sample);
    void rotationReceived(const RotationSample &sample);
    void healthReceived(const PositionHealthSample &health);
    /// Bitfield from the firmware's report 3; only the direct HID source
    /// emits it today.
    void buttonsReceived(quint32 buttons);
    void logReceived(const LogLine &line);
    void connectionChanged(bool connected, const QString &detail);
    void errorOccurred(const QString &message);
    /// Emitted when an on-device orientation calibration request completes.
    void calibrationFinished(bool success, const QString &message);
};
