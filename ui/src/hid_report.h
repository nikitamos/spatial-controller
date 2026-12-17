#pragma once

#include <QtGlobal>

namespace spatial::hid {

/// USB identifiers from the firmware (`make_usb_config`).
constexpr quint16 kVendorId = 0xC0DE;
constexpr quint16 kProductId = 0xCAFE;

/// Report identifiers from `docking::reports`.
constexpr quint8 kPositionReportId = 1;
constexpr quint8 kRotationReportId = 2;
constexpr quint8 kButtonsReportId = 3;

/// HID report payload size: report id + three int16 fields.
constexpr qsizetype kAxisReportSize = 7;
/// HID button report: report id + uint32 flags.
constexpr qsizetype kButtonsReportSize = 5;

/// Parsed input report coming from `/dev/hidraw*`.
struct ParsedReport {
    enum class Kind {
        Unknown,
        Position,
        Rotation,
        Buttons,
    };

    Kind kind = Kind::Unknown;
    qint16 x = 0;
    qint16 y = 0;
    qint16 z = 0;
    quint32 buttons = 0;
};

/// Parse one raw HID report (including the leading report id).
///
/// The device uses little-endian packed `i16` fields, matching the
/// `docking::reports::nav` structs.
[[nodiscard]] ParsedReport parseSpatialReport(const quint8 *data,
                                              qsizetype size);

/// Convert a raw axis value to the normalized [-1, 1] range used by the UI.
[[nodiscard]] double normalizeAxis(qint16 value);

} // namespace spatial::hid
