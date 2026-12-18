#include <QCoreApplication>
#include <QProcess>
#include <QSignalSpy>

#include <optional>

#include <QtTest>

#include "grpc_source.h"
#include "spatial_client.h"

namespace {

constexpr int kTimeoutMs = 5000;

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

class GrpcSourceTest : public QObject
{
    Q_OBJECT

private slots:
    void initTestCase();
    void cleanupTestCase();

    void calibrateOrientationModule();

private:
    bool daemonIsReady();

    QProcess m_daemon;
    QString m_socketName;
};

void GrpcSourceTest::initTestCase()
{
    m_socketName = QStringLiteral("spatial-grpc-source-test-%1")
                       .arg(QCoreApplication::applicationPid());

    m_daemon.setProcessChannelMode(QProcess::ForwardedErrorChannel);
    m_daemon.start(QStringLiteral(SPATIAL_MOCK_DAEMON), {m_socketName});
    QVERIFY2(m_daemon.waitForStarted(kTimeoutMs), "failed to start the mock daemon");
    QTRY_VERIFY_WITH_TIMEOUT(daemonIsReady(), 10000);
}

bool GrpcSourceTest::daemonIsReady()
{
    SpatialClient client(SpatialClient::urlForSocket(m_socketName));
    auto reply = client.lastLog();
    const auto status = waitForFinished(reply.get());
    return status.has_value() && status->isOk();
}

void GrpcSourceTest::cleanupTestCase()
{
    m_daemon.terminate();
    if (!m_daemon.waitForFinished(kTimeoutMs))
        m_daemon.kill();
}

void GrpcSourceTest::calibrateOrientationModule()
{
    GrpcTelemetrySource source(m_socketName);
    QSignalSpy connectionSpy(&source, &TelemetrySource::connectionChanged);
    QSignalSpy finishSpy(&source, &TelemetrySource::calibrationFinished);

    QVERIFY(source.supportsCalibration());
    source.start();
    QTRY_VERIFY_WITH_TIMEOUT(connectionSpy.count() > 0
                                 && connectionSpy.last().at(0).toBool(),
                             kTimeoutMs);

    QVERIFY(source.calibrateOrientationModule());
    // Only one calibration request may be in flight at a time.
    QVERIFY(!source.calibrateOrientationModule());

    QTRY_COMPARE_WITH_TIMEOUT(finishSpy.count(), 1, kTimeoutMs);
    QCOMPARE(finishSpy.at(0).at(0).toBool(), true);
    QVERIFY(finishSpy.at(0).at(1).toString().contains(QStringLiteral("succeeded")));

    source.stop();
}

QTEST_GUILESS_MAIN(GrpcSourceTest)

#include "tst_grpc_source.moc"
