#pragma once

#include <QObject>
#include <QUrl>

#include <memory>

#include <QtGrpc/qgrpccallreply.h>
#include <QtGrpc/qgrpchttp2channel.h>
#include <QtGrpc/qgrpcstream.h>

#include "daemon.qpb.h"
#include "daemon_client.grpc.qpb.h"

// class SpatialLocalChannel;

/// Thin wrapper around the generated QtGrpc client.
///
/// The daemon is reached over a Unix domain socket. Use
/// `SpatialClient::urlForSocket()` to build the channel URL from a filesystem
/// path.
class SpatialClient : public QObject
{
    Q_OBJECT

public:
    using LogSeverity = some::spatial::daemon::LogSeverityGadget::LogSeverity;

    explicit SpatialClient(const QUrl &socketUrl, QObject *parent = nullptr);

    [[nodiscard]] QUrl socketUrl() const { return m_socketUrl; }

    /// Convert a filesystem socket path into a QtGrpc channel URL.
    ///
    /// Accepts either a plain path (`/tmp/daemon.sock`) or an already formed
    /// `unix:` / `unix-abstract:` URL.
    [[nodiscard]] static QUrl urlForSocket(const QString &path);

    [[nodiscard]] std::unique_ptr<QGrpcCallReply> lastLog();
    [[nodiscard]] std::unique_ptr<QGrpcCallReply> calibrateOrientationModule();
    [[nodiscard]] std::unique_ptr<QGrpcCallReply> calibrateShiftModule();
    [[nodiscard]] std::unique_ptr<QGrpcCallReply> uploadCalibrationProfile(
        const some::spatial::daemon::CalibrationProfile &profile);
    [[nodiscard]] std::unique_ptr<QGrpcCallReply> downloadCalibrationProfile();
    [[nodiscard]] std::unique_ptr<QGrpcCallReply> resetDevice();
    [[nodiscard]] std::unique_ptr<QGrpcServerStream> watchLogs(
        LogSeverity minSeverity = LogSeverity::LOG_SEVERITY_TRACE);
    [[nodiscard]] std::unique_ptr<QGrpcServerStream> watchPositionHealth();
    [[nodiscard]] std::unique_ptr<QGrpcServerStream> rawRotations();
    [[nodiscard]] std::unique_ptr<QGrpcServerStream> rawPositions();

private:
    QUrl m_socketUrl;
    std::shared_ptr<QGrpcHttp2Channel> m_channel;
    some::spatial::daemon::SpatialControllerDaemon::Client m_client;
};
