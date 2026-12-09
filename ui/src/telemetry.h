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

/// One orientation report, normalized to [-1, 1].
///
/// Full scale corresponds to roughly +/-180 degrees. The exact convention is
/// defined by the orientation module and may change without affecting the UI.
struct RotationSample {
    double x = 0.0;
    double y = 0.0;
    double z = 0.0;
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

signals:
    void positionReceived(const PositionSample &sample);
    void rotationReceived(const RotationSample &sample);
    /// Bitfield from the firmware's report 3; only the direct HID source
    /// emits it today.
    void buttonsReceived(quint32 buttons);
    void logReceived(const LogLine &line);
    void connectionChanged(bool connected, const QString &detail);
    void errorOccurred(const QString &message);
};
