#include "hid_report.h"

#include <QtEndian>

#include <algorithm>
#include <bit>

namespace spatial::hid {

namespace {

float readFloat(const quint8 *data)
{
    return std::bit_cast<float>(qFromLittleEndian<quint32>(data));
}

} // namespace

ParsedReport parseSpatialReport(const quint8 *data, qsizetype size)
{
    if (!data || size < 1)
        return {};

    ParsedReport report;

    switch (data[0]) {
    case kPositionReportId:
        if (size < kAxisReportSize)
            return {};
        report.kind = ParsedReport::Kind::Position;
        report.x = qFromLittleEndian<qint16>(data + 1);
        report.y = qFromLittleEndian<qint16>(data + 3);
        report.z = qFromLittleEndian<qint16>(data + 5);
        break;

    case kRotationReportId:
        if (size < kRotationReportSize)
            return {};
        report.kind = ParsedReport::Kind::Rotation;
        report.x = qFromLittleEndian<qint16>(data + 1);
        report.y = qFromLittleEndian<qint16>(data + 3);
        report.z = qFromLittleEndian<qint16>(data + 5);
        report.qx = readFloat(data + 7);
        report.qy = readFloat(data + 11);
        report.qz = readFloat(data + 15);
        report.qw = readFloat(data + 19);
        break;

    case kButtonsReportId:
        if (size < kButtonsReportSize)
            return {};
        report.kind = ParsedReport::Kind::Buttons;
        report.buttons = qFromLittleEndian<quint32>(data + 1);
        break;

    case kHealthReportId:
        if (size < kHealthReportSize)
            return {};
        report.kind = ParsedReport::Kind::Health;
        report.healthState = data[1];
        report.faultMask = data[2];
        report.suspectMask = data[3];
        report.saturatedMask = data[4];
        report.sustainedSaturationMask = data[5];
        report.verified = data[6] != 0;
        break;

    default:
        break;
    }

    return report;
}

double normalizeAxis(qint16 value)
{
    return std::clamp(value / 32767.0, -1.0, 1.0);
}

} // namespace spatial::hid
