#include <QCoreApplication>
#include <QProcess>
#include <QTimer>

#include <optional>

#include <QtTest>

#include "spatial_client.h"

using some::spatial::daemon::CalibrationResult;
using some::spatial::daemon::LogEntry;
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
    void watchLogsFiltersBySeverity();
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

void SpatialClientTest::rawRotations()
{
    SpatialClient client(SpatialClient::urlForSocket(m_socketName));
    auto stream = client.rawRotations();

    const auto rotations = collectMessages<RawRotation>(stream.get(), 3);
    stream->cancel();

    QCOMPARE(rotations.size(), 3);
    for (const auto &rotation : rotations)
        QCOMPARE(rotation.rawY(), rotation.rawX() * 2u);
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
