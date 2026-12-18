# Host contract

[`daemon.proto`](daemon.proto) is the single source of truth for the host API.
The daemon serves it over an abstract Unix domain socket (see the top-level
`README.md`), and the generated stubs are consumed by the Blender plugin
(Python) and the Qt UI.

## Services

| RPC | Kind | Purpose |
| --- | --- | --- |
| `WatchLogs(LogFilter)` | server stream | Daemon and device log entries, filtered by minimum severity. |
| `LastLog(Empty)` | unary | The most recent log entry. |
| `RawRotations(Empty)` | server stream | Relative Euler-degree increments (`raw_x/y/z`) and absolute orientation quaternion (`quat`). |
| `RotationMagneticField(Empty)` | server stream | TLE493D and MLX90393 flux densities in mT, with a device timestamp. |
| `RawPositions(Empty)` | server stream | Raw position counters (position module). |
| `WatchFaults(FaultFilter)` | server stream | Fault state transitions; the active set is sent first. |
| `ActiveFaults(Empty)` | unary | The currently active faults. |
| `WatchPositionHealth(Empty)` | server stream | Position-module health; the current health is sent first when available, then every update. |
| `CalibrateOrientationModule(Empty)` | unary | Run orientation-module hard-iron calibration; completes when the device reports the outcome. |
| `CalibrateShiftModule(Empty)` | unary | Run position-module quiescent-offset calibration; completes when the device reports the outcome. |
| `UploadCalibrationProfile(CalibrationProfile)` | unary | Store the profile on the host and upload it to the device. |
| `DownloadCalibrationProfile(Empty)` | unary | Read the device's current calibration profile. |
| `ResetDevice(Empty)` | unary | Ask the device to reset. |

## Logs

The daemon publishes both its own startup entry (origin `host-daemon`, content
`spatial daemon started`) and logs collected from the device (origin `device`).
Device firmware built with the `usb-logging` feature (`make device-build-usb`)
sends `defmt` frames over a USB CDC-ACM serial interface. The daemon spawns a
background collector (`client/src/logs.rs`) that reads that serial port and
decodes each frame using the `.defmt` table embedded in the firmware ELF.

Each decoded frame becomes a `LogEntry`:

- `content` is `file:line: message` when debug locations are available and the
  plain message otherwise;
- `severity` maps the `defmt` level to `LOG_SEVERITY_*`
  (`TRACE`, `DEBUG`, `INFO`, `WARNING`, `ERROR`); frames without a level
  default to `INFO`;
- `timestamp` is the host arrival time formatted as `t=<unix_millis>ms`.

`WatchLogs` validates `min_severity` (unknown values fail with
`INVALID_ARGUMENT`) and streams new entries whose `severity` is at least
`min_severity`. `LastLog` returns the most recently published entry, whether or
not anyone is subscribed to `WatchLogs`.

The collector is configured through environment variables:

| Variable | Meaning |
| --- | --- |
| `SPATIAL_FIRMWARE_ELF` | Firmware ELF with `.defmt` metadata. Defaults to `device/target/thumbv7em-none-eabihf/debug/spatial`, the debug firmware path built by the `Makefile`. |
| `SPATIAL_LOG_PORT` | Serial port to read, e.g. `/dev/ttyACM0`. When unset, the collector auto-detects the device by USB VID/PID (`0xC0DE:0xCAFE`) and falls back to the first USB serial port. |
| `SPATIAL_LOG_BAUD` | Serial baud rate; defaults to `115200`. |

If the ELF cannot be read or lacks `.defmt` data, the daemon logs a warning and
continues without device logs. If the serial port is absent or the device
disconnects, the collector retries in the background without blocking the other
RPCs and reconnects when the device returns.

## Faults

A fault belongs to one sensor and has a kind. The device reports state changes
(raise/clear) over HID report 5 and re-announces active faults once per second —
see [`../docking/README.md`](../docking/README.md) for the wire format — so the
daemon latches the active set and republishes every transition as a `Fault`
message:

- `active = true` — the fault was raised, or its kind changed while it stayed
  active (then a new message with the new kind is sent).
- `active = false` — the fault was cleared; the message still carries the kind
  that was active, so clients can report what went away.

At most one fault is active per sensor. `timestamp_micros` is the host time of
the transition.

`WatchFaults` subscribes before it takes the snapshot, so no transition can be
lost; a transition that happens in between may be delivered twice, and clients
can deduplicate by `timestamp_micros`. `ActiveFaults` is a plain snapshot for
clients that do not want a subscription. When the device disconnects, the
daemon publishes a clear for every latched fault; a device that is still
faulted re-announces it after reconnecting.

Filters are conjunctive and empty fields match everything:

```proto
FaultFilter {
  modules: [MODULE_ID_POSITION],
  kinds:   [FAULT_KIND_INVALID_DATA],
}
```

Only the enumerated values are accepted as filter values; `*_UNSPECIFIED` and
unknown numbers are rejected with `INVALID_ARGUMENT`.

### Identifiers

The HID report uses zero-based identifiers of its own; the gRPC contract
remaps them so that zero stays "unspecified":

| HID `module` | gRPC |
| --- | --- |
| `0` | `MODULE_ID_ROTATION` |
| `1` | `MODULE_ID_POSITION` |

| HID rotation `sensor` | gRPC |
| --- | --- |
| `0` | `ROTATION_SENSOR_ID_TLE493D` |
| `1` | `ROTATION_SENSOR_ID_MLX90393` |

Position sensors are numbered `1..=5` in both layers and are carried in
`PositionModuleFault.sensor`. Unknown identifiers still reach clients (as
`*_UNSPECIFIED` for the rotation sensor, or with the raw number for a
position sensor) so that a firmware/daemon version skew is visible rather
than silently dropped. A report from an unknown module is published without a
`source`, because no known module case would describe it correctly.

## Adding a fault kind

1. Add the variant to `docking::reports::fault::Kind` (wire value `3`, `4`, …).
2. Add the matching enum value to `FaultKind` in `daemon.proto` with the same
   meaning.
3. Map it in `client/src/daemon.rs` (`fault_kind`).
4. Raise it from the module that detects it.

The HID `kind` field has a logical range of `0..=255`, so new kinds do not
change the report descriptor. New sensors do: see `../docking/README.md`.

## Calibration

`CalibrateOrientationModule` sends the device the OUT calibration request (HID
report 6) and waits for the IN completion report (HID report 7). It returns a
`CalibrationResult` carrying the module and a `CalibrationStatus`
(`CALIBRATION_STATUS_SUCCESS` or `CALIBRATION_STATUS_FAILED`); a failed
calibration leaves the previous offsets in place. The call fails with
`ALREADY_EXISTS` while another calibration is running, `UNAVAILABLE` if the
request cannot be delivered, and `DEADLINE_EXCEEDED` if the device does not
finish in time. The wire format is documented in
[`../docking/README.md`](../docking/README.md).

`CalibrateShiftModule` uses the same request/completion reports with module
`1`, shares the single-calibration lock, and stores the five quiescent Hall ADC
offsets (`shift_d1`..`shift_d5`) on success. A profile without a successful
shift calibration carries `shift_valid = false` and is treated as "shift not
calibrated" rather than as zero offsets.

## Position health

The device reports position-module health over HID report 12. The daemon exposes
it as `PositionHealth` on `WatchPositionHealth`:

- `state` is `INIT`, `RUNNING`, `DEGRADED` (one sensor unavailable; affected
  axes are held) or `FAILED` (two or more unavailable; position forced to zero).
- Sensor masks use bit `i` for Hall sensor `i` (D1 = bit 0 .. D5 = bit 4):
  `fault_mask` marks unavailable/unusable sensors, `suspect_mask` marks sensors
  with unconfirmed bad frames, `saturated_mask` marks samples outside the
  linear range, and `sustained_saturation_mask` marks sensors saturated for at
  least five frames.
- `verified` becomes true once array motion has been observed, making the
  stuck-sensor check meaningful.

Electrical/range failures map to `SENSOR_OUT_OF_RANGE` faults; diagnostic
failures (rough noise or stuck sensor) map to `INVALID_DATA`. Sustained
saturation degrades the affected sensor after five frames and is tracked
separately from faults.

## Calibration profiles and device reset

`UploadCalibrationProfile` sends a `CalibrationProfile` to the device and also
stores the same value on the host, replacing any previous profile. In addition
to the six orientation offsets (`tle_x/y/z`, `mlx_x/y/z`, in mT), the profile
carries the five shift offsets (`shift_d1`..`shift_d5`, quiescent ADC codes) and
`shift_valid`. The profile is stored as serialized protobuf in
`~/.config/spatial-controller/calibration.pb`. `DownloadCalibrationProfile`
asks the device for its current profile and returns it; it times out with
`DEADLINE_EXCEEDED` if the device does not report it.

On connect, the daemon automatically uploads the stored profile if the file
exists. When a calibration RPC finishes, the daemon downloads the device's
profile and stores it so the file always reflects the latest offsets.
`ResetDevice` asks the device to reset over HID.

`RawRotation` carries relative Euler-degree increments in `raw_x/y/z` (the
first valid sample has zero increments; clients integrate and wrap the result
to `(-180, 180]`) plus `quat`, a normalized right-handed Hamilton quaternion
(`x`, `y`, `z`, `w`) describing the device's absolute orientation.
