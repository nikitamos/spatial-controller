# Device ↔ host HID interface

The controller is a USB HID device (`VID 0xC0DE`, `PID 0xCAFE`). The report
descriptor lives in [`hid/main.cpp`](../hid/main.cpp) and is generated into
[`docking/src/descriptor.rs`](src/descriptor.rs) by `make hid-descriptor`; do not
edit the generated file.

Report payloads are packed little-endian C structs (`zerocopy` derives on the
Rust side), and the report ID is the first byte on the wire. The navigation
reports use the standard Generic Desktop usages (`X`/`Y`/`Z`, `RX`/`RY`/`RZ`);
the vendor-defined usage page `0xFF00` is used for the controller-specific
fault and calibration reports.

## Report map

| ID | Direction | Type | Rust type | Payload |
| --- | --- | --- | --- | --- |
| 1 | device → host | input | `nav::Position` | `x`, `y`, `z`: `i16`, raw position counts |
| 2 | device → host | input | `nav::Rotation` | `rx`, `ry`, `rz`: `i16`, rotation increment since the previous report, degrees |
| 3 | device → host | input | `nav::Buttons` | `u32` bit field, one bit per button |
| 4 | device → host | input | `nav::RawRotationMeasurements` | `tle_x/y/z`, `mlx_x/y/z`: `f32`, magnetic flux in mT; `timestamp_micros`: `u64`, microseconds since boot |
| 5 | device → host | input | `fault::Fault` | fault record, see below |
| 6 | host → device | output | `calibration::CalibrationRequest` | `module`: `u8`, starts calibration |
| 7 | device → host | input | `calibration::CalibrationFinished` | `module`, `status`: `u8`, calibration outcome |

All reports fit in the 48-byte report buffers (`INPUT_BUFFER_SIZE` /
`OUTPUT_BUFFER_SIZE`).

## Fault report (report ID 5)

Vendor usage page `0xFF00`, usages:

| Usage | Field | Logical range |
| --- | --- | --- |
| `0x01` | `FAULT_MODULE` | 0..=1 |
| `0x02` | `FAULT_SENSOR` | 0..=5 |
| `0x03` | `FAULT_KIND` | 0..=255 |
| `0x04` | `FAULT_STATE` | 0..=1 |

Wire layout:

| Byte | Field | Values |
| --- | --- | --- |
| 0 | report ID | `5` |
| 1 | module | `0` orientation, `1` position |
| 2 | sensor | orientation: `0` TLE493D, `1` MLX90393; position: `1..=5` |
| 3 | kind | `0` none, `1` sensor out of range, `2` invalid data |
| 4 | state | `0` cleared, `1` active |

The device sends a report when the state of a sensor changes, so the host has
to latch the records to know the full set of active faults. Active faults are
re-announced once per second so that a daemon that starts or reconnects while a
fault persists still learns about it; the daemon ignores repeats that do not
change its latched state. A sensor has at most one fault at a time: if the kind
changes while the fault stays active, the device sends a new `active` record
with the new kind. A cleared record carries the kind that was active before, so
the host can report what went away.

`kind` values (see [`src/reports.rs`](src/reports.rs), `fault::Kind`):

- `1` **out of range** — the module could not obtain a usable sample: the
  sensor did not answer on its bus (NACK, timeout), or the sample is outside
  the range the module can represent (clipped at the sensor's full scale).
- `2` **invalid data** — the sensor answered, but the sample failed validation
  (non-finite values, impossible data).

The kind is a single byte with a logical range of `0..=255`, so new kinds do not
require a descriptor change. Adding a sensor outside `0..=5` does: edit
`hid/main.cpp`, run `make hid-descriptor`, and extend `fault::RotationSensor` or
the position sensor numbering in the same commit. Keep the existing values
stable — they are part of the wire format.

The daemon parses the identifiers (logging unknown ones), latches the active
set and republishes every transition over the `WatchFaults` / `ActiveFaults`
gRPC methods; see [`contracts/daemon.proto`](../contracts/daemon.proto).

## Calibration reports (report IDs 6 and 7)

Vendor usage page `0xFF00`, usages:

| Usage | Field | Logical range |
| --- | --- | --- |
| `0x05` | `CALIBRATION_MODULE` | 0..=1 |
| `0x06` | `CALIBRATION_STATUS` | 0..=1 |

The host starts a calibration by sending report ID `6` on the output endpoint:

| Byte | Field | Values |
| --- | --- | --- |
| 0 | report ID | `6` |
| 1 | module | `0` orientation, `1` position |

While the calibration runs, the device does not send rotation reports. When it
finishes, it sends report ID `7` on the input endpoint:

| Byte | Field | Values |
| --- | --- | --- |
| 0 | report ID | `7` |
| 1 | module | `0` orientation, `1` position |
| 2 | status | `0` success, `1` failed |

The daemon waits for the matching `Finished` report before completing the
`CalibrateOrientationModule` gRPC call and rejects concurrent calls with
`ALREADY_EXISTS`. The calibration procedure itself lives in
`device/spatial/src/orientation/mod.rs` (`calibrate`).
