#include "hid/page/button.hpp"
#include "hid/page/generic_desktop.hpp"
#include "hid/page/sensor.hpp"
#include "hid/rdf/descriptor.hpp"
#include "hid/rdf/global_items.hpp"
#include "hid/rdf/main_items.hpp"
#include "hid/report.hpp"
#include <cstdint>
#include <iomanip>
#include <iostream>
#include <limits>

using namespace hid::rdf;
using namespace hid::page;

template <typename Int>
constexpr auto logical_full_range = logical_limits(
    std::numeric_limits<Int>::min(), std::numeric_limits<Int>::max());
template <typename Int>
constexpr auto physical_full_range = physical_limits(
    std::numeric_limits<Int>::min(), std::numeric_limits<Int>::max());

// clang-format off
constexpr auto magnetometer = collection::physical(
    logical_full_range<uint32_t>,
    usage(sensor::DATA_FIELD_MAGNETIC_FLUX_X_AXIS),
    usage(sensor::DATA_FIELD_MAGNETIC_FLUX_Y_AXIS),
    usage(sensor::DATA_FIELD_MAGNETIC_FLUX_Z_AXIS)
    // report_size(32),
    // report_count(3),
    // input::absolute_variable()
);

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
      input::absolute_variable()
    ),
    collection::physical(
      report_id(3),
      logical_limits(0, 1),
      report_size(1),
      report_count(32),
      usage_page<button>(),
      input::absolute_variable()
    ),
    collection::application(
      report_id(4),
      logical_full_range<uint32_t>,
      magnetometer,
      magnetometer,
      // usage(sensor::DATA_FIELD_MAGNETIC_FLUX_X_AXIS),
      // usage(sensor::DATA_FIELD_MAGNETIC_FLUX_Y_AXIS),
      // usage(sensor::DATA_FIELD_MAGNETIC_FLUX_Z_AXIS),
      report_size(32),
      report_count(6),
      input::absolute_variable()
    )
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