#pragma once

#include <QString>
#include <QTimer>

#include <memory>

#include "telemetry.h"

class SpatialClient;
class QGrpcCallReply;
class QGrpcServerStream;

/// Telemetry source backed by the host daemon's gRPC API.
///
/// This translation unit is only compiled when the Qt Grpc and Protobuf
/// modules are available. It reconnects automatically, so the UI survives a
/// daemon restart or a temporarily unavailable socket.
class GrpcTelemetrySource final : public TelemetrySource
{
    Q_OBJECT

public:
    explicit GrpcTelemetrySource(QString socketName, QObject *parent = nullptr);
    ~GrpcTelemetrySource() override;

    void start() override;
    void stop() override;

    [[nodiscard]] QString displayName() const override;

private:
    void connectStreams();
    void teardown();
    void fail(const QString &message);

    QString m_socketName;
    std::unique_ptr<SpatialClient> m_client;
    std::unique_ptr<QGrpcCallReply> m_lastLog;
    std::unique_ptr<QGrpcServerStream> m_positions;
    std::unique_ptr<QGrpcServerStream> m_rotations;
    std::unique_ptr<QGrpcServerStream> m_logs;
    QTimer m_reconnect;
    bool m_running = false;
};
