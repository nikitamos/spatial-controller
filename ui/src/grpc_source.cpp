#include "grpc_source.h"

#include <algorithm>

#include <QtGrpc/qgrpcoperation.h>
#include <QtGrpc/qgrpcstatus.h>

#include "spatial_client.h"

using some::spatial::daemon::LogEntry;
using some::spatial::daemon::LogFilter;
using some::spatial::daemon::RawPosition;
using some::spatial::daemon::RawRotation;

namespace {

constexpr double kFullScale = 32767.0;

double normalize(int value)
{
    return std::clamp(value / kFullScale, -1.0, 1.0);
}

} // namespace

GrpcTelemetrySource::GrpcTelemetrySource(QString socketName, QObject *parent)
    : TelemetrySource(parent), m_socketName(std::move(socketName))
{
    m_reconnect.setSingleShot(true);
    connect(&m_reconnect, &QTimer::timeout, this, [this] {
        if (m_running)
            start();
    });
}

GrpcTelemetrySource::~GrpcTelemetrySource()
{
    GrpcTelemetrySource::stop();
}

QString GrpcTelemetrySource::displayName() const
{
    return QStringLiteral("gRPC daemon");
}

void GrpcTelemetrySource::start()
{
    m_running = true;
    if (m_client)
        return;

    emit connectionChanged(false,
                           QStringLiteral("connecting to %1…").arg(m_socketName));

    m_client = std::make_unique<SpatialClient>(
        SpatialClient::urlForSocket(m_socketName));

    m_lastLog = m_client->lastLog();
    auto *lastLog = m_lastLog.get();
    connect(lastLog, &QGrpcOperation::finished, this,
            [this, lastLog](const QGrpcStatus &status) {
                if (!m_running)
                    return;
                if (!status.isOk()) {
                    fail(status.message());
                    return;
                }

                if (const auto entry = lastLog->read<LogEntry>()) {
                    emit logReceived({entry->timestamp(), entry->origin(),
                                      entry->content(),
                                      static_cast<int>(entry->severity())});
                }

                emit connectionChanged(
                    true, QStringLiteral("daemon · %1").arg(m_socketName));
            });

    connectStreams();
}

void GrpcTelemetrySource::connectStreams()
{
    m_positions = m_client->rawPositions();
    auto *positions = m_positions.get();
    connect(positions, &QGrpcServerStream::messageReceived, this,
            [this, positions] {
                if (!m_running)
                    return;
                const auto sample = positions->read<RawPosition>();
                if (!sample)
                    return;

                emit positionReceived({normalize(sample->rawX()),
                                       normalize(sample->rawY()),
                                       normalize(sample->rawZ())});
            });
    connect(positions, &QGrpcOperation::finished, this,
            [this](const QGrpcStatus &status) {
                if (!m_running)
                    return;
                fail(status.isOk() ? QStringLiteral("position stream closed")
                                   : status.message());
            });

    m_rotations = m_client->rawRotations();
    auto *rotations = m_rotations.get();
    connect(rotations, &QGrpcServerStream::messageReceived, this,
            [this, rotations] {
                if (!m_running)
                    return;
                const auto sample = rotations->read<RawRotation>();
                if (!sample)
                    return;

                emit rotationReceived({normalize(sample->rawX()),
                                       normalize(sample->rawY()),
                                       normalize(sample->rawZ())});
            });
    connect(rotations, &QGrpcOperation::finished, this,
            [this](const QGrpcStatus &status) {
                if (!m_running)
                    return;
                fail(status.isOk() ? QStringLiteral("rotation stream closed")
                                   : status.message());
            });

    m_logs = m_client->watchLogs();
    auto *logs = m_logs.get();
    connect(logs, &QGrpcServerStream::messageReceived, this, [this, logs] {
        if (!m_running)
            return;
        const auto entry = logs->read<LogEntry>();
        if (!entry)
            return;

        emit logReceived({entry->timestamp(), entry->origin(), entry->content(),
                          static_cast<int>(entry->severity())});
    });
    connect(logs, &QGrpcOperation::finished, this,
            [this](const QGrpcStatus &status) {
                if (!m_running)
                    return;
                fail(status.isOk() ? QStringLiteral("log stream closed")
                                   : status.message());
            });
}

void GrpcTelemetrySource::stop()
{
    m_running = false;
    m_reconnect.stop();
    teardown();
    emit connectionChanged(false, QStringLiteral("disconnected"));
}

void GrpcTelemetrySource::teardown()
{
    if (m_positions) {
        m_positions->cancel();
        m_positions.reset();
    }
    if (m_rotations) {
        m_rotations->cancel();
        m_rotations.reset();
    }
    if (m_logs) {
        m_logs->cancel();
        m_logs.reset();
    }
    m_lastLog.reset();
    m_client.reset();
}

void GrpcTelemetrySource::fail(const QString &message)
{
    if (!m_running || m_reconnect.isActive())
        return;

    emit connectionChanged(false, message);
    emit errorOccurred(message);

    // Tear down from the event loop so the stream that reported the failure
    // is not destroyed inside its own signal handler.
    QTimer::singleShot(0, this, [this] { teardown(); });
    m_reconnect.start(1500);
}
