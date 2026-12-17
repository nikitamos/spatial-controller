#include "spatial_client.h"

#include <QFileInfo>

#include <QtProtobufWellKnownTypes/google/protobuf/empty.qpb.h>
#include <qgrpchttp2channel.h>

using some::spatial::daemon::LogEntry;
using some::spatial::daemon::LogFilter;
using some::spatial::daemon::RawPosition;
using some::spatial::daemon::RawRotation;

namespace {

QString socketPathFromUrl(const QUrl &url)
{
    if (url.scheme() == QLatin1String("unix")
        || url.scheme() == QLatin1String("unix-abstract")) {
        return url.host() + url.path();
    }

    return url.toLocalFile();
}

} // namespace

SpatialClient::SpatialClient(const QUrl &socketUrl, QObject *parent)
    : QObject(parent), m_socketUrl(socketUrl),
      m_channel(std::make_shared<QGrpcHttp2Channel>(socketUrl)),
      m_client(this) {
  m_client.attachChannel(m_channel);
}

QUrl SpatialClient::urlForSocket(const QString &path)
{
    if (path.startsWith(QLatin1String("unix:"))
        || path.startsWith(QLatin1String("unix-abstract:"))) {
        return QUrl(path);
    }

    QUrl url;
    url.setScheme(QStringLiteral("unix-abstract"));
    url.setHost(path);
    return url;
}

std::unique_ptr<QGrpcCallReply> SpatialClient::lastLog()
{
    return m_client.LastLog(google::protobuf::Empty{});
}

std::unique_ptr<QGrpcCallReply> SpatialClient::calibrateOrientationModule()
{
    return m_client.CalibrateOrientationModule(google::protobuf::Empty{});
}

std::unique_ptr<QGrpcCallReply> SpatialClient::calibrateShiftModule()
{
    return m_client.CalibrateShiftModule(google::protobuf::Empty{});
}

std::unique_ptr<QGrpcCallReply> SpatialClient::uploadCalibrationProfile(
    const some::spatial::daemon::CalibrationProfile &profile)
{
    return m_client.UploadCalibrationProfile(profile);
}

std::unique_ptr<QGrpcCallReply> SpatialClient::downloadCalibrationProfile()
{
    return m_client.DownloadCalibrationProfile(google::protobuf::Empty{});
}

std::unique_ptr<QGrpcCallReply> SpatialClient::resetDevice()
{
    return m_client.ResetDevice(google::protobuf::Empty{});
}

std::unique_ptr<QGrpcServerStream> SpatialClient::watchLogs(LogSeverity minSeverity)
{
    LogFilter filter;
    filter.setMinSeverity(minSeverity);
    return m_client.WatchLogs(filter);
}

std::unique_ptr<QGrpcServerStream> SpatialClient::watchPositionHealth()
{
    return m_client.WatchPositionHealth(google::protobuf::Empty{});
}

std::unique_ptr<QGrpcServerStream> SpatialClient::rawRotations()
{
    return m_client.RawRotations(google::protobuf::Empty{});
}

std::unique_ptr<QGrpcServerStream> SpatialClient::rawPositions()
{
    return m_client.RawPositions(google::protobuf::Empty{});
}
