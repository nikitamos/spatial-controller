#include "hid_report.h"

#include <QtEndian>

#include <algorithm>

namespace spatial::hid {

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
        if (size < kAxisReportSize)
            return {};
        report.kind = ParsedReport::Kind::Rotation;
        report.x = qFromLittleEndian<qint16>(data + 1);
        report.y = qFromLittleEndian<qint16>(data + 3);
        report.z = qFromLittleEndian<qint16>(data + 5);
        break;

    case kButtonsReportId:
        if (size < kButtonsReportSize)
            return {};
        report.kind = ParsedReport::Kind::Buttons;
        report.buttons = qFromLittleEndian<quint32>(data + 1);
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
