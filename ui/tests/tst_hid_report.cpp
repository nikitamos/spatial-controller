#include <QtTest>

#include <cmath>

#include "hid_report.h"

class HidReportTest : public QObject
{
    Q_OBJECT

private slots:
    void parsesPosition();
    void parsesRotation();
    void parsesHealth();
    void parsesButtons();
    void rejectsUnknownOrTruncatedReports();
    void normalizesAxisValues();
};

void HidReportTest::parsesPosition()
{
    // Report id 1, three little-endian int16 values:
    // x = -32768, y = 32767, z = -12345.
    const quint8 report[] = {
        spatial::hid::kPositionReportId,
        0x00, 0x80,
        0xFF, 0x7F,
        0xC7, 0xCF,
    };

    const auto parsed = spatial::hid::parseSpatialReport(
        report, static_cast<qsizetype>(sizeof report));

    QCOMPARE(parsed.kind, spatial::hid::ParsedReport::Kind::Position);
    QCOMPARE(parsed.x, static_cast<qint16>(-32768));
    QCOMPARE(parsed.y, static_cast<qint16>(32767));
    QCOMPARE(parsed.z, static_cast<qint16>(-12345));
}

void HidReportTest::parsesRotation()
{
    // Report id 2: delta rx = 1, ry = -2, rz = 100 degrees, followed by the
    // absolute quaternion q = (0.5, -0.25, 0.125, 1.0) in x, y, z, w order.
    const quint8 report[] = {
        spatial::hid::kRotationReportId,
        0x01, 0x00,
        0xFE, 0xFF,
        0x64, 0x00,
        0x00, 0x00, 0x00, 0x3F, // qx = 0.5f
        0x00, 0x00, 0x80, 0xBE, // qy = -0.25f
        0x00, 0x00, 0x00, 0x3E, // qz = 0.125f
        0x00, 0x00, 0x80, 0x3F, // qw = 1.0f
    };
    QCOMPARE(static_cast<qsizetype>(sizeof report),
             spatial::hid::kRotationReportSize);

    const auto parsed = spatial::hid::parseSpatialReport(
        report, static_cast<qsizetype>(sizeof report));

    QCOMPARE(parsed.kind, spatial::hid::ParsedReport::Kind::Rotation);
    QCOMPARE(parsed.x, static_cast<qint16>(1));
    QCOMPARE(parsed.y, static_cast<qint16>(-2));
    QCOMPARE(parsed.z, static_cast<qint16>(100));
    QVERIFY(std::abs(parsed.qx - 0.5F) < 1e-6F);
    QVERIFY(std::abs(parsed.qy + 0.25F) < 1e-6F);
    QVERIFY(std::abs(parsed.qz - 0.125F) < 1e-6F);
    QVERIFY(std::abs(parsed.qw - 1.0F) < 1e-6F);
}

void HidReportTest::parsesHealth()
{
    const quint8 report[] = {
        spatial::hid::kHealthReportId,
        0x02, // HID system state Degraded -> proto Degraded (3)
        0x05, // fault mask D1 + D3
        0x0A, // suspect mask D2 + D4
        0x03, // saturated mask D1 + D2
        0x04, // sustained saturation D3
        0x01, // verified
    };
    QCOMPARE(static_cast<qsizetype>(sizeof report),
             spatial::hid::kHealthReportSize);

    const auto parsed = spatial::hid::parseSpatialReport(
        report, static_cast<qsizetype>(sizeof report));

    QCOMPARE(parsed.kind, spatial::hid::ParsedReport::Kind::Health);
    QCOMPARE(parsed.healthState, quint8(2));
    QCOMPARE(parsed.faultMask, quint8(0x05));
    QCOMPARE(parsed.suspectMask, quint8(0x0A));
    QCOMPARE(parsed.saturatedMask, quint8(0x03));
    QCOMPARE(parsed.sustainedSaturationMask, quint8(0x04));
    QCOMPARE(parsed.verified, true);
}

void HidReportTest::parsesButtons()
{
    const quint8 report[] = {
        spatial::hid::kButtonsReportId,
        0x05, 0x00, 0x00, 0x00,
    };

    const auto parsed = spatial::hid::parseSpatialReport(
        report, static_cast<qsizetype>(sizeof report));

    QCOMPARE(parsed.kind, spatial::hid::ParsedReport::Kind::Buttons);
    QCOMPARE(parsed.buttons, quint32(0x00000005));

    const quint8 allPressed[] = {
        spatial::hid::kButtonsReportId,
        0xFF, 0xFF, 0xFF, 0xFF,
    };
    QCOMPARE(spatial::hid::parseSpatialReport(
                 allPressed, static_cast<qsizetype>(sizeof allPressed))
                 .buttons,
             quint32(0xFFFFFFFF));
}

void HidReportTest::rejectsUnknownOrTruncatedReports()
{
    const quint8 unknown[] = {9, 1, 2, 3, 4, 5, 6};
    QCOMPARE(spatial::hid::parseSpatialReport(
                 unknown, static_cast<qsizetype>(sizeof unknown))
                 .kind,
             spatial::hid::ParsedReport::Kind::Unknown);

    const quint8 truncatedPosition[] = {
        spatial::hid::kPositionReportId, 0x01, 0x00, 0x02, 0x00, 0x03,
    };
    QCOMPARE(spatial::hid::parseSpatialReport(
                 truncatedPosition,
                 static_cast<qsizetype>(sizeof truncatedPosition))
                 .kind,
             spatial::hid::ParsedReport::Kind::Unknown);

    // The old orientation report had no quaternion and must now be rejected.
    const quint8 truncatedRotation[] = {
        spatial::hid::kRotationReportId,
        0x01, 0x00, 0x02, 0x00, 0x03, 0x00,
    };
    QCOMPARE(spatial::hid::parseSpatialReport(
                 truncatedRotation,
                 static_cast<qsizetype>(sizeof truncatedRotation))
                 .kind,
             spatial::hid::ParsedReport::Kind::Unknown);

    const quint8 truncatedButtons[] = {
        spatial::hid::kButtonsReportId, 0x01, 0x00, 0x00,
    };
    QCOMPARE(spatial::hid::parseSpatialReport(
                 truncatedButtons, static_cast<qsizetype>(sizeof truncatedButtons))
                 .kind,
             spatial::hid::ParsedReport::Kind::Unknown);

    const quint8 truncatedHealth[] = {
        spatial::hid::kHealthReportId, 0x01, 0x00, 0x00, 0x00, 0x00,
    };
    QCOMPARE(spatial::hid::parseSpatialReport(
                 truncatedHealth,
                 static_cast<qsizetype>(sizeof truncatedHealth))
                 .kind,
             spatial::hid::ParsedReport::Kind::Unknown);

    QCOMPARE(spatial::hid::parseSpatialReport(nullptr, 0).kind,
             spatial::hid::ParsedReport::Kind::Unknown);
}

void HidReportTest::normalizesAxisValues()
{
    QCOMPARE(spatial::hid::normalizeAxis(0), 0.0);
    QCOMPARE(spatial::hid::normalizeAxis(32767), 1.0);
    QCOMPARE(spatial::hid::normalizeAxis(-32768), -1.0);
    QCOMPARE(spatial::hid::normalizeAxis(16384), 16384 / 32767.0);
}

QTEST_GUILESS_MAIN(HidReportTest)

#include "tst_hid_report.moc"
