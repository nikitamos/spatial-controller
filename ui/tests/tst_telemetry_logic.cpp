#include <QtTest>

#include "health.h"
#include "rotation_integrator.h"

class TelemetryLogicTest : public QObject
{
    Q_OBJECT

private slots:
    void wrapsDegrees();
    void integratesDeltas();
    void resetsIntegrator();
    void formatsHealth();
};

void TelemetryLogicTest::wrapsDegrees()
{
    QCOMPARE(wrapDegrees(0.0), 0.0);
    QCOMPARE(wrapDegrees(180.0), 180.0);
    QCOMPARE(wrapDegrees(-180.0), 180.0);
    QCOMPARE(wrapDegrees(181.0), -179.0);
    QCOMPARE(wrapDegrees(-181.0), 179.0);
    QCOMPARE(wrapDegrees(359.0), -1.0);
    QCOMPARE(wrapDegrees(-359.0), 1.0);
    QCOMPARE(wrapDegrees(540.0), 180.0);
    QCOMPARE(wrapDegrees(-540.0), 180.0);
    QCOMPARE(wrapDegrees(720.0), 0.0);
}

void TelemetryLogicTest::integratesDeltas()
{
    RotationIntegrator integrator;

    const RotationSample first = integrator.integrate({0.0, 0.0, 0.0});
    QCOMPARE(first.x, 0.0);
    QCOMPARE(first.y, 0.0);
    QCOMPARE(first.z, 0.0);

    const RotationSample second = integrator.integrate({10.0, 170.0, -170.0});
    QCOMPARE(second.x, 10.0);
    QCOMPARE(second.y, 170.0);
    QCOMPARE(second.z, -170.0);

    const RotationSample wrapped = integrator.integrate({5.0, 20.0, -20.0});
    QCOMPARE(wrapped.x, 15.0);
    QCOMPARE(wrapped.y, -170.0);
    QCOMPARE(wrapped.z, 170.0);

    const RotationSample current = integrator.current();
    QCOMPARE(current.x, 15.0);
    QCOMPARE(current.y, -170.0);
    QCOMPARE(current.z, 170.0);
}

void TelemetryLogicTest::resetsIntegrator()
{
    RotationIntegrator integrator;
    (void)integrator.integrate({30.0, -40.0, 50.0});
    integrator.reset();

    const RotationSample sample = integrator.integrate({5.0, 0.0, 0.0});
    QCOMPARE(sample.x, 5.0);
    QCOMPARE(sample.y, 0.0);
    QCOMPARE(sample.z, 0.0);
}

void TelemetryLogicTest::formatsHealth()
{
    QCOMPARE(spatial::health::stateName(PositionHealthState::Init),
             QStringLiteral("INIT"));
    QCOMPARE(spatial::health::stateName(PositionHealthState::Running),
             QStringLiteral("RUNNING"));
    QCOMPARE(spatial::health::stateName(PositionHealthState::Degraded),
             QStringLiteral("DEGRADED"));
    QCOMPARE(spatial::health::stateName(PositionHealthState::Failed),
             QStringLiteral("FAILED"));
    QCOMPARE(spatial::health::stateName(PositionHealthState::Unspecified),
             QStringLiteral("UNKNOWN"));

    QVERIFY(spatial::health::stateColor(PositionHealthState::Running)
            != spatial::health::stateColor(PositionHealthState::Failed));
    QCOMPARE(spatial::health::formatMask(0), QStringLiteral("0x00"));
    QCOMPARE(spatial::health::formatMask(0x15), QStringLiteral("0x15"));
    QCOMPARE(spatial::health::formatMask(0x1F), QStringLiteral("0x1F"));
}

QTEST_GUILESS_MAIN(TelemetryLogicTest)

#include "tst_telemetry_logic.moc"
