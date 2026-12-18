#include "grpc_source.h"

#include <algorithm>

#include <QtGrpc/qgrpcoperation.h>
#include <QtGrpc/qgrpcstatus.h>

#include "spatial_client.h"

using some::spatial::daemon::CalibrationResult;
using some::spatial::daemon::LogEntry;
using some::spatial::daemon::PositionHealth;
using some::spatial::daemon::RawPosition;
using some::spatial::daemon::RawRotation;

namespace {

constexpr double kFullScale = 32767.0;

double normalize(int value)
{
    return std::clamp(value / kFullScale, -1.0, 1.0);
}

PositionHealthState mapHealthState(int value)
{
    if (value < static_cast<int>(PositionHealthState::Unspecified)
        || value > static_cast<int>(PositionHealthState::Failed)) {
        return PositionHealthState::Unspecified;
    }
    return static_cast<PositionHealthState>(value);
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

    const auto setupRetry = [this](QTimer &timer, Stream stream) {
        timer.setSingleShot(true);
        connect(&timer, &QTimer::timeout, this,
                [this, stream] { connectStream(stream); });
    };
    setupRetry(m_positionRetry, Stream::Positions);
    setupRetry(m_rotationRetry, Stream::Rotations);
    setupRetry(m_logRetry, Stream::Logs);
    setupRetry(m_healthRetry, Stream::Health);
}

GrpcTelemetrySource::~GrpcTelemetrySource()
{
    GrpcTelemetrySource::stop();
}

QString GrpcTelemetrySource::displayName() const
{
    return QStringLiteral("gRPC daemon");
}

bool GrpcTelemetrySource::calibrateOrientationModule()
{
    if (!m_running || !m_client || m_calibration)
        return false;

    m_calibration = m_client->calibrateOrientationModule();
    auto *reply = m_calibration.get();
    connect(reply, &QGrpcOperation::finished, this,
            [this, reply](const QGrpcStatus &status) {
                bool success = false;
                QString message;

                if (!status.isOk()) {
                    message = QStringLiteral("orientation calibration failed: %1")
                                  .arg(status.message());
                } else if (auto result = reply->read<CalibrationResult>()) {
                    const auto module = result->module();
                    const auto outcome = result->status();
                    if (module
                        != some::spatial::daemon::ModuleIdGadget::ModuleId::
                            MODULE_ID_ROTATION) {
                        message = QStringLiteral(
                            "orientation calibration returned the wrong module");
                    } else if (outcome
                               == some::spatial::daemon::CalibrationStatusGadget::
                                   CalibrationStatus::
                                       CALIBRATION_STATUS_SUCCESS) {
                        success = true;
                        message = QStringLiteral(
                            "orientation calibration succeeded");
                    } else {
                        message = QStringLiteral(
                            "orientation calibration failed on the device");
                    }
                } else {
                    message = QStringLiteral(
                        "orientation calibration returned no result");
                }

                if (m_calibration.get() == reply)
                    m_calibration.release()->deleteLater();
                emit calibrationFinished(success, message);
            });
    return true;
}

QGrpcServerStream *GrpcTelemetrySource::streamFor(Stream stream) const
{
    switch (stream) {
    case Stream::Positions:
        return m_positions.get();
    case Stream::Rotations:
        return m_rotations.get();
    case Stream::Logs:
        return m_logs.get();
    case Stream::Health:
        return m_health.get();
    }
    return nullptr;
}

QTimer &GrpcTelemetrySource::retryTimer(Stream stream)
{
    switch (stream) {
    case Stream::Positions:
        return m_positionRetry;
    case Stream::Rotations:
        return m_rotationRetry;
    case Stream::Logs:
        return m_logRetry;
    case Stream::Health:
        return m_healthRetry;
    }
    return m_positionRetry;
}

void GrpcTelemetrySource::clearStream(Stream stream)
{
    switch (stream) {
    case Stream::Positions:
        if (m_positions) {
            m_positions->cancel();
            m_positions.reset();
        }
        break;
    case Stream::Rotations:
        if (m_rotations) {
            m_rotations->cancel();
            m_rotations.reset();
        }
        m_rotationIntegrator.reset();
        break;
    case Stream::Logs:
        if (m_logs) {
            m_logs->cancel();
            m_logs.reset();
        }
        break;
    case Stream::Health:
        if (m_health) {
            m_health->cancel();
            m_health.reset();
        }
        break;
    }
}

void GrpcTelemetrySource::scheduleReconnect(Stream stream, int delayMs)
{
    QGrpcServerStream *const current = streamFor(stream);
    if (!current)
        return;

    // Destroy the finished stream from the event loop rather than inside its
    // own finished signal handler.
    const quint64 generation = m_generation;
    QTimer::singleShot(0, this,
                       [this, stream, current, delayMs, generation] {
        if (generation != m_generation || !m_running
            || streamFor(stream) != current) {
            return;
        }
        clearStream(stream);
        retryTimer(stream).start(delayMs);
    });
}

void GrpcTelemetrySource::onStreamFinished(Stream stream, QGrpcServerStream *which,
                                           const QGrpcStatus &status,
                                           const QString &name)
{
    if (!m_running || streamFor(stream) != which)
        return;

    if (!status.isOk()) {
        emit errorOccurred(
            QStringLiteral("%1 stream failed: %2").arg(name, status.message()));
        scheduleReconnect(stream, 1000);
        return;
    }

    // A normal server-side completion is not fatal: keep the client and the
    // other streams alive, and re-open only this stream after a short delay.
    scheduleReconnect(stream, 250);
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
    ++m_generation;
    m_rotationIntegrator.reset();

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
    connectStream(Stream::Positions);
    connectStream(Stream::Rotations);
    connectStream(Stream::Logs);
    connectStream(Stream::Health);
}

void GrpcTelemetrySource::connectStream(Stream stream)
{
    if (!m_running || !m_client || streamFor(stream))
        return;

    switch (stream) {
    case Stream::Positions: {
        m_positions = m_client->rawPositions();
        auto *positions = m_positions.get();
        connect(positions, &QGrpcServerStream::messageReceived, this,
                [this, positions] {
                    if (!m_running || m_positions.get() != positions)
                        return;
                    const auto sample = positions->read<RawPosition>();
                    if (!sample)
                        return;

                    emit positionReceived({normalize(sample->rawX()),
                                           normalize(sample->rawY()),
                                           normalize(sample->rawZ())});
                });
        connect(positions, &QGrpcOperation::finished, this,
                [this, positions](const QGrpcStatus &status) {
                    onStreamFinished(Stream::Positions, positions, status,
                                     QStringLiteral("position"));
                });
        break;
    }

    case Stream::Rotations: {
        m_rotationIntegrator.reset();
        m_rotations = m_client->rawRotations();
        auto *rotations = m_rotations.get();
        connect(rotations, &QGrpcServerStream::messageReceived, this,
                [this, rotations] {
                    if (!m_running || m_rotations.get() != rotations)
                        return;
                    const auto sample = rotations->read<RawRotation>();
                    if (!sample)
                        return;

                    // Firmware sends relative Euler-degree increments; keep
                    // absolute angles in degrees for the widgets.
                    const RotationSample delta{
                        static_cast<double>(sample->rawX()),
                        static_cast<double>(sample->rawY()),
                        static_cast<double>(sample->rawZ()),
                    };
                    emit rotationReceived(m_rotationIntegrator.integrate(delta));
                });
        connect(rotations, &QGrpcOperation::finished, this,
                [this, rotations](const QGrpcStatus &status) {
                    onStreamFinished(Stream::Rotations, rotations, status,
                                     QStringLiteral("rotation"));
                });
        break;
    }

    case Stream::Logs: {
        m_logs = m_client->watchLogs();
        auto *logs = m_logs.get();
        connect(logs, &QGrpcServerStream::messageReceived, this, [this, logs] {
            if (!m_running || m_logs.get() != logs)
                return;
            const auto entry = logs->read<LogEntry>();
            if (!entry)
                return;

            emit logReceived({entry->timestamp(), entry->origin(),
                              entry->content(),
                              static_cast<int>(entry->severity())});
        });
        connect(logs, &QGrpcOperation::finished, this,
                [this, logs](const QGrpcStatus &status) {
                    onStreamFinished(Stream::Logs, logs, status,
                                     QStringLiteral("log"));
                });
        break;
    }

    case Stream::Health: {
        m_health = m_client->watchPositionHealth();
        auto *health = m_health.get();
        connect(health, &QGrpcServerStream::messageReceived, this,
                [this, health] {
                    if (!m_running || m_health.get() != health)
                        return;
                    const auto sample = health->read<PositionHealth>();
                    if (!sample)
                        return;

                    PositionHealthSample healthSample;
                    healthSample.state = mapHealthState(
                        static_cast<int>(sample->state()));
                    healthSample.faultMask = sample->faultMask();
                    healthSample.suspectMask = sample->suspectMask();
                    healthSample.saturatedMask = sample->saturatedMask();
                    healthSample.sustainedSaturationMask =
                        sample->sustainedSaturationMask();
                    healthSample.verified = sample->verified();
                    emit healthReceived(healthSample);
                });
        connect(health, &QGrpcOperation::finished, this,
                [this, health](const QGrpcStatus &status) {
                    onStreamFinished(Stream::Health, health, status,
                                     QStringLiteral("health"));
                });
        break;
    }
    }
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
    ++m_generation;
    m_positionRetry.stop();
    m_rotationRetry.stop();
    m_logRetry.stop();
    m_healthRetry.stop();

    clearStream(Stream::Positions);
    clearStream(Stream::Rotations);
    clearStream(Stream::Logs);
    clearStream(Stream::Health);
    m_calibration.reset();
    m_lastLog.reset();
    m_client.reset();
}

void GrpcTelemetrySource::fail(const QString &message)
{
    if (!m_running || m_reconnect.isActive())
        return;

    emit connectionChanged(false, message);
    emit errorOccurred(message);

    // Tear down from the event loop so the reply that reported the failure is
    // not destroyed inside its own signal handler.
    QTimer::singleShot(0, this, [this] {
        if (!m_running)
            return;
        teardown();
        m_reconnect.start(1500);
    });
}
