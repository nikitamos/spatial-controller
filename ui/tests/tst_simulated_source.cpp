#include <QSignalSpy>
#include <QtTest>

#include <cmath>

#include "simulated_source.h"

class SimulatedSourceTest : public QObject
{
    Q_OBJECT

private slots:
    void initTestCase();
    void emitsNormalizedSamples();
};

void SimulatedSourceTest::initTestCase()
{
    qRegisterMetaType<PositionSample>("PositionSample");
    qRegisterMetaType<RotationSample>("RotationSample");
    qRegisterMetaType<PositionHealthSample>("PositionHealthSample");
    qRegisterMetaType<LogLine>("LogLine");
}

void SimulatedSourceTest::emitsNormalizedSamples()
{
    SimulatedTelemetrySource source;
    QSignalSpy positions(&source, &TelemetrySource::positionReceived);
    QSignalSpy rotations(&source, &TelemetrySource::rotationReceived);
    QSignalSpy health(&source, &TelemetrySource::healthReceived);
    QSignalSpy logs(&source, &TelemetrySource::logReceived);
    QSignalSpy connection(&source, &TelemetrySource::connectionChanged);

    source.start();
    QTRY_VERIFY_WITH_TIMEOUT(positions.count() >= 5, 2000);
    QTRY_VERIFY_WITH_TIMEOUT(rotations.count() >= 5, 2000);
    QTRY_VERIFY_WITH_TIMEOUT(!health.isEmpty(), 2000);
    QTRY_VERIFY_WITH_TIMEOUT(!logs.isEmpty(), 2000);

    QVERIFY(connection.count() >= 1);
    QCOMPARE(connection.first().at(0).toBool(), true);

    for (const auto &arguments : positions) {
        const auto sample = qvariant_cast<PositionSample>(arguments.at(0));
        QVERIFY(std::abs(sample.x) <= 1.0);
        QVERIFY(std::abs(sample.y) <= 1.0);
        QVERIFY(std::abs(sample.z) <= 1.0);
    }

    for (const auto &arguments : rotations) {
        const auto sample = qvariant_cast<RotationSample>(arguments.at(0));
        QVERIFY(std::abs(sample.x) <= 180.0);
        QVERIFY(std::abs(sample.y) <= 180.0);
        QVERIFY(std::abs(sample.z) <= 180.0);
    }

    const auto sample = qvariant_cast<PositionHealthSample>(
        health.first().at(0));
    QCOMPARE(sample.state, PositionHealthState::Running);
    QCOMPARE(sample.faultMask, quint32(0));
    QCOMPARE(sample.verified, true);

    source.stop();
}

QTEST_GUILESS_MAIN(SimulatedSourceTest)

#include "tst_simulated_source.moc"
