#pragma once

#include <QString>
#include <QTimer>

#include <memory>

#include "rotation_integrator.h"
#include "telemetry.h"

class SpatialClient;
class QGrpcCallReply;
class QGrpcServerStream;
class QGrpcStatus;

/// Telemetry source backed by the host daemon's gRPC API.
///
/// This translation unit is only compiled when the Qt Grpc and Protobuf
/// modules are available. Each stream reconnects independently, so a closed
/// log stream does not tear down live telemetry and a daemon restart only
/// retries the affected RPCs. A missing daemon triggers a full client retry.
class GrpcTelemetrySource final : public TelemetrySource
{
    Q_OBJECT

public:
    explicit GrpcTelemetrySource(QString socketName, QObject *parent = nullptr);
    ~GrpcTelemetrySource() override;

    void start() override;
    void stop() override;

    [[nodiscard]] QString displayName() const override;
    [[nodiscard]] int expectedPeriodMs() const override { return 20; }
    [[nodiscard]] bool supportsCalibration() const override { return true; }
    bool calibrateOrientationModule() override;

private:
    enum class Stream {
        Positions,
        Rotations,
        Logs,
        Health,
    };

    void connectStreams();
    void connectStream(Stream stream);
    void scheduleReconnect(Stream stream, int delayMs);
    void clearStream(Stream stream);
    [[nodiscard]] QGrpcServerStream *streamFor(Stream stream) const;
    [[nodiscard]] QTimer &retryTimer(Stream stream);
    void onStreamFinished(Stream stream, QGrpcServerStream *which,
                          const QGrpcStatus &status, const QString &name);
    void teardown();
    void fail(const QString &message);

    QString m_socketName;
    std::unique_ptr<SpatialClient> m_client;
    std::unique_ptr<QGrpcCallReply> m_lastLog;
    std::unique_ptr<QGrpcCallReply> m_calibration;
    std::unique_ptr<QGrpcServerStream> m_positions;
    std::unique_ptr<QGrpcServerStream> m_rotations;
    std::unique_ptr<QGrpcServerStream> m_logs;
    std::unique_ptr<QGrpcServerStream> m_health;
    QTimer m_positionRetry;
    QTimer m_rotationRetry;
    QTimer m_logRetry;
    QTimer m_healthRetry;
    QTimer m_reconnect;
    RotationIntegrator m_rotationIntegrator;
    quint64 m_generation = 0;
    bool m_running = false;
};
