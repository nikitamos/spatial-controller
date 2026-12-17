#include "hid/page/button.hpp"
#include "hid/page/generic_desktop.hpp"
#include "hid/page/sensor.hpp"
#include "hid/rdf/descriptor.hpp"
#include "hid/rdf/global_items.hpp"
#include "hid/rdf/main_items.hpp"
#include "hid/rdf/unit.hpp"
#include "hid/report.hpp"
#include <cstdint>
#include <iomanip>
#include <iostream>
#include <limits>

using namespace hid::rdf;
using namespace hid::page;

// Vendor-defined usage page used by the controller's own reports.
//
// Page 0xFF00 is reserved for vendor use, so the usages below cannot collide
// with any standard HID usage.
namespace spatial {
enum class page : std::uint16_t {};
enum class usage : std::uint16_t {
  FAULT_MODULE = 0x01,
  FAULT_SENSOR = 0x02,
  FAULT_KIND = 0x03,
  FAULT_STATE = 0x04,
  CALIBRATION_MODULE = 0x05,
  CALIBRATION_STATUS = 0x06,
  PROFILE_TLE_X = 0x07,
  PROFILE_TLE_Y = 0x08,
  PROFILE_TLE_Z = 0x09,
  PROFILE_MLX_X = 0x0A,
  PROFILE_MLX_Y = 0x0B,
  PROFILE_MLX_Z = 0x0C,
  PROFILE_REQUEST = 0x0D,
  DEVICE_RESET = 0x0E,
  QUATERNION_X = 0x0F,
  QUATERNION_Y = 0x10,
  QUATERNION_Z = 0x11,
  QUATERNION_W = 0x12,
  PROFILE_SHIFT_D1 = 0x13,
  PROFILE_SHIFT_D2 = 0x14,
  PROFILE_SHIFT_D3 = 0x15,
  PROFILE_SHIFT_D4 = 0x16,
  PROFILE_SHIFT_D5 = 0x17,
  PROFILE_SHIFT_VALID = 0x18,
  RAW_TLE_X = 0x19,
  RAW_TLE_Y = 0x1A,
  RAW_TLE_Z = 0x1B,
  RAW_MLX_X = 0x1C,
  RAW_MLX_Y = 0x1D,
  RAW_MLX_Z = 0x1E,
  RAW_TIMESTAMP = 0x1F,
  HEALTH_SYSTEM = 0x20,
  HEALTH_FAULT_MASK = 0x21,
  HEALTH_SUSPECT_MASK = 0x22,
  HEALTH_SATURATED_MASK = 0x23,
  HEALTH_SUSTAINED_MASK = 0x24,
  HEALTH_VERIFIED = 0x25,
};
} // namespace spatial

namespace hid::page {
template <> constexpr auto get_info<spatial::page>() {
  return info(0xFF00, 0xFFFF, "Spatial Controller");
}
template <> constexpr auto get_info<spatial::usage>() {
  return info(0xFF00, 0xFFFF, "Spatial Controller");
}
} // namespace hid::page

template <typename Int>
constexpr auto logical_full_range = logical_limits(
    std::numeric_limits<Int>::min(), std::numeric_limits<Int>::max());
template <typename Int>
constexpr auto physical_full_range = physical_limits(
    std::numeric_limits<Int>::min(), std::numeric_limits<Int>::max());

// clang-format off
// Vendor-defined fault report (input, report ID 5).
//
// One record per report: which module raised the fault, which sensor of the
// module, why, and whether the fault was raised or cleared. The device sends a
// report only on a state change; the host latches the records.
//
//    module: 0 = orientation, 1 = position
//    sensor: orientation -> 0 = TLE493D, 1 = MLX90393
//            position    -> 1..=5 (the position module numbers its sensors)
//    kind:   1 = sensor out of range, 2 = invalid data (more may follow)
//    state:  0 = cleared, 1 = active
constexpr auto fault_report = collection::application(
    usage_page<spatial::page>(),
    report_id(5),
    logical_limits(0, 1),
    usage<1>(spatial::usage::FAULT_MODULE),
    report_size(8),
    report_count(1),
    input::absolute_variable(),
    logical_limits(0, 5),
    usage<1>(spatial::usage::FAULT_SENSOR),
    report_size(8),
    report_count(1),
    input::absolute_variable(),
    logical_limits(0, 255),
    usage<1>(spatial::usage::FAULT_KIND),
    report_size(8),
    report_count(1),
    input::absolute_variable(),
    logical_limits(0, 1),
    usage<1>(spatial::usage::FAULT_STATE),
    report_size(8),
    report_count(1),
    input::absolute_variable());

// Vendor-defined calibration request (output, report ID 6).
//
// Asks the device to calibrate a module.
//
//    module: 0 = orientation, 1 = position
constexpr auto calibration_request_report = collection::application(
    usage_page<spatial::page>(),
    report_id(6),
    logical_limits(0, 1),
    usage<1>(spatial::usage::CALIBRATION_MODULE),
    report_size(8),
    report_count(1),
    output::absolute_variable());

// Vendor-defined calibration completion (input, report ID 7).
//
// Announces that a calibration run finished.
//
//    module: 0 = orientation, 1 = position
//    status: 0 = success, 1 = failed
constexpr auto calibration_finished_report = collection::application(
    usage_page<spatial::page>(),
    report_id(7),
    logical_limits(0, 1),
    usage<1>(spatial::usage::CALIBRATION_MODULE),
    report_size(8),
    report_count(1),
    input::absolute_variable(),
    logical_limits(0, 1),
    usage<1>(spatial::usage::CALIBRATION_STATUS),
    report_size(8),
    report_count(1),
    input::absolute_variable());

// Vendor-defined calibration profile upload (output, report ID 8).
//
// Six 32-bit orientation offsets in millitesla (tle_x/y/z, mlx_x/y/z), five
// 32-bit position-module quiescent ADC offsets (shift_d1..d5), and one
// validity byte.
constexpr auto profile_upload_report = collection::application(
    usage_page<spatial::page>(),
    report_id(8),
    logical_full_range<uint32_t>,
    usage<1>(spatial::usage::PROFILE_TLE_X),
    usage<1>(spatial::usage::PROFILE_TLE_Y),
    usage<1>(spatial::usage::PROFILE_TLE_Z),
    usage<1>(spatial::usage::PROFILE_MLX_X),
    usage<1>(spatial::usage::PROFILE_MLX_Y),
    usage<1>(spatial::usage::PROFILE_MLX_Z),
    usage<1>(spatial::usage::PROFILE_SHIFT_D1),
    usage<1>(spatial::usage::PROFILE_SHIFT_D2),
    usage<1>(spatial::usage::PROFILE_SHIFT_D3),
    usage<1>(spatial::usage::PROFILE_SHIFT_D4),
    usage<1>(spatial::usage::PROFILE_SHIFT_D5),
    report_size(32),
    report_count(11),
    output::absolute_variable(),
    logical_limits(0, 255),
    usage<1>(spatial::usage::PROFILE_SHIFT_VALID),
    report_size(8),
    report_count(1),
    output::absolute_variable());

// Vendor-defined calibration profile request (output, report ID 9).
//
// Payload: one reserved byte.
constexpr auto profile_request_report = collection::application(
    usage_page<spatial::page>(),
    report_id(9),
    logical_limits(0, 255),
    usage<1>(spatial::usage::PROFILE_REQUEST),
    report_size(8),
    report_count(1),
    output::absolute_variable());

// Vendor-defined calibration profile report (input, report ID 10).
//
// Same fields as the upload report.
constexpr auto profile_report = collection::application(
    usage_page<spatial::page>(),
    report_id(10),
    logical_full_range<uint32_t>,
    usage<1>(spatial::usage::PROFILE_TLE_X),
    usage<1>(spatial::usage::PROFILE_TLE_Y),
    usage<1>(spatial::usage::PROFILE_TLE_Z),
    usage<1>(spatial::usage::PROFILE_MLX_X),
    usage<1>(spatial::usage::PROFILE_MLX_Y),
    usage<1>(spatial::usage::PROFILE_MLX_Z),
    usage<1>(spatial::usage::PROFILE_SHIFT_D1),
    usage<1>(spatial::usage::PROFILE_SHIFT_D2),
    usage<1>(spatial::usage::PROFILE_SHIFT_D3),
    usage<1>(spatial::usage::PROFILE_SHIFT_D4),
    usage<1>(spatial::usage::PROFILE_SHIFT_D5),
    report_size(32),
    report_count(11),
    input::absolute_variable(),
    logical_limits(0, 255),
    usage<1>(spatial::usage::PROFILE_SHIFT_VALID),
    report_size(8),
    report_count(1),
    input::absolute_variable());

// Vendor-defined device reset request (output, report ID 11).
//
// Payload: one reserved byte.
constexpr auto device_reset_report = collection::application(
    usage_page<spatial::page>(),
    report_id(11),
    logical_limits(0, 255),
    usage<1>(spatial::usage::DEVICE_RESET),
    report_size(8),
    report_count(1),
    output::absolute_variable());

// Vendor-defined position-module health report (input, report ID 12).
//
// System state plus four sensor bitmasks (D1 = bit 0 .. D5 = bit 4) and the
// verification flag. All fields are one byte.
constexpr auto health_report = collection::application(
    usage_page<spatial::page>(),
    report_id(12),
    logical_limits(0, 3),
    usage<1>(spatial::usage::HEALTH_SYSTEM),
    report_size(8),
    report_count(1),
    input::absolute_variable(),
    logical_limits(0, 255),
    usage<1>(spatial::usage::HEALTH_FAULT_MASK),
    report_size(8),
    report_count(1),
    input::absolute_variable(),
    logical_limits(0, 255),
    usage<1>(spatial::usage::HEALTH_SUSPECT_MASK),
    report_size(8),
    report_count(1),
    input::absolute_variable(),
    logical_limits(0, 255),
    usage<1>(spatial::usage::HEALTH_SATURATED_MASK),
    report_size(8),
    report_count(1),
    input::absolute_variable(),
    logical_limits(0, 255),
    usage<1>(spatial::usage::HEALTH_SUSTAINED_MASK),
    report_size(8),
    report_count(1),
    input::absolute_variable(),
    logical_limits(0, 1),
    usage<1>(spatial::usage::HEALTH_VERIFIED),
    report_size(8),
    report_count(1),
    input::absolute_variable());

constexpr auto controller_report_desc = descriptor(
    usage_page<generic_desktop>(),
    usage(generic_desktop::MULTI_AXIS_CONTROLLER),
    collection::application(
      collection::physical(
        report_id(1),
        logical_full_range<int16_t>,
        physical_full_range<int16_t>,
        usage(generic_desktop::X),
        usage(generic_desktop::Y),
        usage(generic_desktop::Z),
        report_size(16),
        report_count(3),
        input::absolute_variable()
      )
    ),
    collection::physical(
      report_id(2),
      logical_full_range<int16_t>,
      physical_full_range<int16_t>,
      usage(generic_desktop::RX),
      usage(generic_desktop::RY),
      usage(generic_desktop::RZ),
      report_size(16),
      report_count(3),
      input::absolute_variable(),
      // Absolute orientation quaternion, components in x, y, z, w order.
      usage_page<spatial::page>(),
      logical_full_range<uint32_t>,
      usage<1>(spatial::usage::QUATERNION_X),
      usage<1>(spatial::usage::QUATERNION_Y),
      usage<1>(spatial::usage::QUATERNION_Z),
      usage<1>(spatial::usage::QUATERNION_W),
      report_size(32),
      report_count(4),
      input::absolute_variable()
    ),
    collection::physical(
      report_id(3),
      logical_limits(0, 1),
      report_size(1),
      report_count(32),
      usage_page<button>(),
      usage_limits(button(1), button(32)),
      input::absolute_variable()
    ),
    collection::application(
      usage_page<spatial::page>(),
      report_id(4),
      logical_full_range<uint32_t>,
      usage<1>(spatial::usage::RAW_TLE_X),
      usage<1>(spatial::usage::RAW_TLE_Y),
      usage<1>(spatial::usage::RAW_TLE_Z),
      usage<1>(spatial::usage::RAW_MLX_X),
      usage<1>(spatial::usage::RAW_MLX_Y),
      usage<1>(spatial::usage::RAW_MLX_Z),
      report_size(32),
      report_count(6),
      input::absolute_variable(),
      // Timestamp in microseconds since boot (64-bit).
      logical_full_range<uint32_t>,
      usage<1>(spatial::usage::RAW_TIMESTAMP),
      report_size(64),
      report_count(1),
      input::absolute_variable()
    ),
    fault_report,
    calibration_request_report,
    calibration_finished_report,
    profile_upload_report,
    profile_request_report,
    profile_report,
    device_reset_report,
    health_report
    // collection::application(
    //     usage(generic_desktop::POINTER),
    //     collection::physical(
    //         usage_extended_limits(button(1), button(3)),
    //         logical_limits(0, 1), // _limits combine _min and _max
    //         report_count(3), report_size(1), input::absolute_variable(),
    //         input::padding(
    //             5), // combines report_count(1), report_size(param), and input()
    //         usage(generic_desktop::X), usage(generic_desktop::Y),
    //         logical_limits(-127, 127), report_count(2), report_size(8),
    //         input::relative_variable()))
  );
// clang-format on
int main() {
  std::cout << "//! Contains USB HID descriptor of the spatial controller\n\n"
               "//! This module is @generated automatically. Do not edit it "
               "manually.\n"
               "//! Instead, edit the HID descriptor in the hid/main.cpp and "
               "re-generate it using the following command:\n"
               "//! `make hid-descriptor`\n\n"
               "/// HID descriptor of the spatial controller.\n"
               "pub const DESCRIPTOR: [u8; "
            << controller_report_desc.size() << "] = [";
  for (auto x : controller_report_desc) {
    std::cout << "0x" << std::setfill('0') << std::setw(2) << std::hex
              << (uint32_t)x << ", ";
  }
  std::cout << "];";
}