#include <QtTest>

#include "hid_report.h"

class HidReportTest : public QObject
{
    Q_OBJECT

private slots:
    void parsesPosition();
    void parsesRotation();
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
    // Report id 2, rx = 1, ry = -2, rz = 100.
    const quint8 report[] = {
        spatial::hid::kRotationReportId,
        0x01, 0x00,
        0xFE, 0xFF,
        0x64, 0x00,
    };

    const auto parsed = spatial::hid::parseSpatialReport(
        report, static_cast<qsizetype>(sizeof report));

    QCOMPARE(parsed.kind, spatial::hid::ParsedReport::Kind::Rotation);
    QCOMPARE(parsed.x, static_cast<qint16>(1));
    QCOMPARE(parsed.y, static_cast<qint16>(-2));
    QCOMPARE(parsed.z, static_cast<qint16>(100));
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

    const quint8 truncatedButtons[] = {
        spatial::hid::kButtonsReportId, 0x01, 0x00, 0x00,
    };
    QCOMPARE(spatial::hid::parseSpatialReport(
                 truncatedButtons, static_cast<qsizetype>(sizeof truncatedButtons))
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
