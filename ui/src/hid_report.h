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
constexpr quint8 kHealthReportId = 12;

/// Position report: report id + three int16 fields.
constexpr qsizetype kAxisReportSize = 7;
/// Rotation report: report id + three int16 Euler-degree deltas + four f32
/// absolute quaternion components (x, y, z, w).
constexpr qsizetype kRotationReportSize = 23;
/// HID button report: report id + uint32 flags.
constexpr qsizetype kButtonsReportSize = 5;
/// Health report: report id + system state + four mask bytes + verified byte.
constexpr qsizetype kHealthReportSize = 7;

/// Parsed input report coming from `/dev/hidraw*`.
struct ParsedReport {
    enum class Kind {
        Unknown,
        Position,
        Rotation,
        Buttons,
        Health,
    };

    Kind kind = Kind::Unknown;
    qint16 x = 0;
    qint16 y = 0;
    qint16 z = 0;
    float qx = 0.0F;
    float qy = 0.0F;
    float qz = 0.0F;
    float qw = 0.0F;
    quint32 buttons = 0;
    quint8 healthState = 0;
    quint8 faultMask = 0;
    quint8 suspectMask = 0;
    quint8 saturatedMask = 0;
    quint8 sustainedSaturationMask = 0;
    bool verified = false;
};

/// Parse one raw HID report (including the leading report id).
///
/// The device uses little-endian packed fields, matching the
/// `docking::reports` structs. Rotation values are relative Euler-degree
/// increments; the absolute orientation quaternion is carried alongside them.
[[nodiscard]] ParsedReport parseSpatialReport(const quint8 *data,
                                              qsizetype size);

/// Convert a raw axis value to the normalized [-1, 1] range used by the UI.
[[nodiscard]] double normalizeAxis(qint16 value);

} // namespace spatial::hid
