#pragma once

#include <QTimer>

#include <memory>

#include "rotation_integrator.h"
#include "telemetry.h"

class QSocketNotifier;

/// Direct USB HID transport.
///
/// Reads the controller's input reports straight from `/dev/hidraw*` with
/// Linux ioctls, without `hidapi`, the daemon, or the optional Qt Grpc
/// modules. The device is matched by VID/PID and by the Multi-Axis Controller
/// usage in its HID report descriptor.
///
/// The firmware streams position and relative rotation reports at ~1 kHz;
/// samples are coalesced into ~60 Hz UI updates so the widgets stay responsive.
/// The source also re-scans for the device every second, so plugging it in
/// after start (or after a disconnect) attaches automatically.
class HidTelemetrySource final : public TelemetrySource
{
    Q_OBJECT

public:
    explicit HidTelemetrySource(QObject *parent = nullptr);
    ~HidTelemetrySource() override;

    void start() override;
    void stop() override;

    [[nodiscard]] QString displayName() const override;
    [[nodiscard]] int expectedPeriodMs() const override { return 16; }

private slots:
    void tryOpen();
    void onReadyRead();
    void flushSamples();

private:
    void closeDevice();
    void deviceLost(const QString &reason);
    void handleReport(const quint8 *data, qsizetype size);
    [[nodiscard]] QString findDevice(bool *permissionDenied) const;

    int m_fd = -1;
    QString m_devicePath;
    std::unique_ptr<QSocketNotifier> m_notifier;

    QTimer m_retry;
    QTimer m_flush;

    PositionSample m_position;
    RotationSample m_rotation;
    RotationIntegrator m_rotationIntegrator;
    bool m_newPosition = false;
    bool m_newRotation = false;
    bool m_haveButtons = false;
    quint32 m_buttons = 0;

    bool m_running = false;
    bool m_missingReported = false;
};
