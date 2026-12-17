#include <QCoreApplication>
#include <QProcess>
#include <QTimer>

#include <cmath>
#include <optional>

#include <QtTest>

#include "spatial_client.h"

using some::spatial::daemon::CalibrationProfile;
using some::spatial::daemon::CalibrationResult;
using some::spatial::daemon::LogEntry;
using some::spatial::daemon::PositionHealth;
using some::spatial::daemon::RawPosition;
using some::spatial::daemon::RawRotation;

namespace {

constexpr int kTimeoutMs = 5000;

template <typename T>
QList<T> collectMessages(QGrpcServerStream *stream, int count)
{
    QList<T> messages;
    QEventLoop loop;

    QObject::connect(stream, &QGrpcServerStream::messageReceived, &loop, [&] {
        const auto message = stream->read<T>();
        if (!message)
            return;

        messages.append(*message);
        if (messages.size() >= count)
            loop.quit();
    });

    QTimer::singleShot(kTimeoutMs, &loop, &QEventLoop::quit);
    loop.exec();
    return messages;
}

std::optional<QGrpcStatus> waitForFinished(QGrpcOperation *operation)
{
    std::optional<QGrpcStatus> status;
    QEventLoop loop;

    QObject::connect(operation, &QGrpcOperation::finished, &loop,
                     [&](const QGrpcStatus &result) {
                         status = result;
                         loop.quit();
                     });

    QTimer::singleShot(kTimeoutMs, &loop, &QEventLoop::quit);
    loop.exec();
    return status;
}

} // namespace

class SpatialClientTest : public QObject
{
    Q_OBJECT

private slots:
    void initTestCase();
    void cleanupTestCase();

    void urlForSocketUsesAbstractNamespace();

    void lastLog();
    void calibrateOrientationModule();
    void calibrateShiftModule();
    void uploadDownloadCalibrationProfile();
    void resetDevice();
    void watchLogsFiltersBySeverity();
    void watchPositionHealth();
    void rawRotations();
    void rawPositions();

private:
    bool daemonIsReady();

    QProcess m_daemon;
    QString m_socketName;
};

void SpatialClientTest::initTestCase()
{
    // Abstract sockets live in the kernel namespace instead of the filesystem,
    // so use a unique name to keep parallel test runs isolated.
    m_socketName = QStringLiteral("spatial-test-%1")
                       .arg(QCoreApplication::applicationPid());

    m_daemon.setProcessChannelMode(QProcess::ForwardedErrorChannel);
    m_daemon.start(QStringLiteral(SPATIAL_MOCK_DAEMON), {m_socketName});
    QVERIFY2(m_daemon.waitForStarted(kTimeoutMs), "failed to start the mock daemon");
    QTRY_VERIFY_WITH_TIMEOUT(daemonIsReady(), 10000);
}

bool SpatialClientTest::daemonIsReady()
{
    SpatialClient client(SpatialClient::urlForSocket(m_socketName));
    auto reply = client.lastLog();
    const auto status = waitForFinished(reply.get());
    return status.has_value() && status->isOk();
}

void SpatialClientTest::cleanupTestCase()
{
    m_daemon.terminate();
    if (!m_daemon.waitForFinished(kTimeoutMs))
        m_daemon.kill();
}

void SpatialClientTest::urlForSocketUsesAbstractNamespace()
{
    const QUrl url = SpatialClient::urlForSocket(QStringLiteral("spatial-daemon"));
    QCOMPARE(url.scheme(), QStringLiteral("unix-abstract"));
    QCOMPARE(url.host(), QStringLiteral("spatial-daemon"));
}

void SpatialClientTest::lastLog()
{
    SpatialClient client(SpatialClient::urlForSocket(m_socketName));

    auto reply = client.lastLog();
    const auto status = waitForFinished(reply.get());
    QVERIFY2(status.has_value(), "LastLog timed out");
    QVERIFY2(status->isOk(), qPrintable(status->message()));

    const auto entry = reply->read<LogEntry>();
    QVERIFY(entry.has_value());
    QCOMPARE(entry->origin(), QStringLiteral("mock-daemon"));
    QCOMPARE(entry->severity(),
             some::spatial::daemon::LogSeverityGadget::LogSeverity::LOG_SEVERITY_INFO);
}

void SpatialClientTest::calibrateOrientationModule()
{
    SpatialClient client(SpatialClient::urlForSocket(m_socketName));

    auto reply = client.calibrateOrientationModule();
    const auto status = waitForFinished(reply.get());
    QVERIFY2(status.has_value(), "CalibrateOrientationModule timed out");
    QVERIFY2(status->isOk(), qPrintable(status->message()));

    const auto result = reply->read<CalibrationResult>();
    QVERIFY(result.has_value());
    QCOMPARE(result->module(),
             some::spatial::daemon::ModuleIdGadget::ModuleId::MODULE_ID_ROTATION);
    QCOMPARE(result->status(),
             some::spatial::daemon::CalibrationStatusGadget::CalibrationStatus::
                 CALIBRATION_STATUS_SUCCESS);
}

void SpatialClientTest::calibrateShiftModule()
{
    SpatialClient client(SpatialClient::urlForSocket(m_socketName));

    auto reply = client.calibrateShiftModule();
    const auto status = waitForFinished(reply.get());
    QVERIFY2(status.has_value(), "CalibrateShiftModule timed out");
    QVERIFY2(status->isOk(), qPrintable(status->message()));

    const auto result = reply->read<CalibrationResult>();
    QVERIFY(result.has_value());
    QCOMPARE(result->module(),
             some::spatial::daemon::ModuleIdGadget::ModuleId::MODULE_ID_POSITION);
    QCOMPARE(result->status(),
             some::spatial::daemon::CalibrationStatusGadget::CalibrationStatus::
                 CALIBRATION_STATUS_SUCCESS);

    auto download = client.downloadCalibrationProfile();
    const auto downloadStatus = waitForFinished(download.get());
    QVERIFY2(downloadStatus.has_value(), "DownloadCalibrationProfile timed out");
    QVERIFY2(downloadStatus->isOk(), qPrintable(downloadStatus->message()));

    const auto profile = download->read<CalibrationProfile>();
    QVERIFY(profile.has_value());
    QVERIFY(profile->shiftValid());
    QCOMPARE(profile->shiftD1(), 2048.0F);
    QCOMPARE(profile->shiftD5(), 2048.0F);
}

void SpatialClientTest::uploadDownloadCalibrationProfile()
{
    SpatialClient client(SpatialClient::urlForSocket(m_socketName));

    CalibrationProfile profile;
    profile.setTleX(1.5f);
    profile.setTleY(-2.5f);
    profile.setTleZ(3.5f);
    profile.setMlxX(-4.5f);
    profile.setMlxY(5.5f);
    profile.setMlxZ(-6.5f);
    profile.setShiftD1(2010.0f);
    profile.setShiftD2(2011.0f);
    profile.setShiftD3(2012.0f);
    profile.setShiftD4(2013.0f);
    profile.setShiftD5(2014.0f);
    profile.setShiftValid(true);

    auto upload = client.uploadCalibrationProfile(profile);
    const auto uploadStatus = waitForFinished(upload.get());
    QVERIFY2(uploadStatus.has_value(), "UploadCalibrationProfile timed out");
    QVERIFY2(uploadStatus->isOk(), qPrintable(uploadStatus->message()));

    auto download = client.downloadCalibrationProfile();
    const auto downloadStatus = waitForFinished(download.get());
    QVERIFY2(downloadStatus.has_value(), "DownloadCalibrationProfile timed out");
    QVERIFY2(downloadStatus->isOk(), qPrintable(downloadStatus->message()));

    const auto downloaded = download->read<CalibrationProfile>();
    QVERIFY(downloaded.has_value());
    QCOMPARE(downloaded->tleX(), profile.tleX());
    QCOMPARE(downloaded->tleY(), profile.tleY());
    QCOMPARE(downloaded->tleZ(), profile.tleZ());
    QCOMPARE(downloaded->mlxX(), profile.mlxX());
    QCOMPARE(downloaded->mlxY(), profile.mlxY());
    QCOMPARE(downloaded->mlxZ(), profile.mlxZ());
    QCOMPARE(downloaded->shiftD1(), profile.shiftD1());
    QCOMPARE(downloaded->shiftD2(), profile.shiftD2());
    QCOMPARE(downloaded->shiftD3(), profile.shiftD3());
    QCOMPARE(downloaded->shiftD4(), profile.shiftD4());
    QCOMPARE(downloaded->shiftD5(), profile.shiftD5());
    QCOMPARE(downloaded->shiftValid(), profile.shiftValid());
}

void SpatialClientTest::resetDevice()
{
    SpatialClient client(SpatialClient::urlForSocket(m_socketName));

    auto reply = client.resetDevice();
    const auto status = waitForFinished(reply.get());
    QVERIFY2(status.has_value(), "ResetDevice timed out");
    QVERIFY2(status->isOk(), qPrintable(status->message()));
}

void SpatialClientTest::watchLogsFiltersBySeverity()
{
    SpatialClient client(SpatialClient::urlForSocket(m_socketName));
    auto stream = client.watchLogs(
        some::spatial::daemon::LogSeverityGadget::LogSeverity::LOG_SEVERITY_WARNING);

    const auto entries = collectMessages<LogEntry>(stream.get(), 3);
    stream->cancel();

    QCOMPARE(entries.size(), 3);
    for (const auto &entry : entries) {
        QVERIFY(static_cast<int>(entry.severity())
                >= static_cast<int>(
                    some::spatial::daemon::LogSeverityGadget::LogSeverity::LOG_SEVERITY_WARNING));
    }
}

void SpatialClientTest::watchPositionHealth()
{
    SpatialClient client(SpatialClient::urlForSocket(m_socketName));
    auto stream = client.watchPositionHealth();

    const auto health = collectMessages<PositionHealth>(stream.get(), 1);
    stream->cancel();

    QCOMPARE(health.size(), 1);
    QCOMPARE(health.first().state(),
             some::spatial::daemon::PositionSystemStateGadget::PositionSystemState::
                 POSITION_SYSTEM_STATE_RUNNING);
    QCOMPARE(health.first().faultMask(), 0u);
    QCOMPARE(health.first().suspectMask(), 0u);
    QCOMPARE(health.first().saturatedMask(), 0u);
    QCOMPARE(health.first().sustainedSaturationMask(), 0u);
    QCOMPARE(health.first().verified(), true);
}

void SpatialClientTest::rawRotations()
{
    SpatialClient client(SpatialClient::urlForSocket(m_socketName));
    auto stream = client.rawRotations();

    const auto rotations = collectMessages<RawRotation>(stream.get(), 3);
    stream->cancel();

    QCOMPARE(rotations.size(), 3);
    for (int i = 0; i < rotations.size(); ++i) {
        const auto &rotation = rotations.at(i);
        QCOMPARE(rotation.rawX(), 0);
        QCOMPARE(rotation.rawZ(), 0);
        QCOMPARE(rotation.rawY(), i == 0 ? 0 : 1);
        QVERIFY(rotation.hasQuat());
        const auto &q = rotation.quat();
        const double norm = std::sqrt(q.x() * q.x() + q.y() * q.y()
                                     + q.z() * q.z() + q.w() * q.w());
        QVERIFY(std::abs(norm - 1.0) < 1e-6);
    }
}

void SpatialClientTest::rawPositions()
{
    SpatialClient client(SpatialClient::urlForSocket(m_socketName));
    auto stream = client.rawPositions();

    const auto positions = collectMessages<RawPosition>(stream.get(), 3);
    stream->cancel();

    QCOMPARE(positions.size(), 3);
    for (const auto &position : positions)
        QCOMPARE(position.rawZ(), position.rawX() * 3u);
}

QTEST_MAIN(SpatialClientTest)

#include "tst_spatial_client.moc"
