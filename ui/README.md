# Spatial visualizer (Qt 6 prototype)

Prototype control panel for the Spatial 6-DoF controller. It consumes daemon
telemetry (`RawPositions`, `RawRotations`, `WatchLogs`,
`WatchPositionHealth`), reads the device directly over USB HID, or falls back
to a simulator, and renders the device state in a single window.

![Visualizer prototype](docs/visualizer.png)

## What the interface shows

- **Device view** — an isometric scene with the 2×2 Hall-sensor array, the
  central Z sensor, the moving magnet puck, its height above the plate, a
  fading motion trail, and the orientation triad reported by the orientation
  module.
- **Connection** — transport and endpoint (abstract socket, `/dev/hidrawN`, or
  `in-process`), state pill and a short diagnostic line. A telemetry watchdog
  marks data **STALE** after `max(3 × report period, 300 ms)` and **LOST**
  after `max(10 × report period, 1500 ms)`, dims the last scene, and reconnects
  the source. gRPC streams reconnect independently; a normal stream completion
  only reopens that stream.
- **Position** — normalized X/Y/Z values with centre-origin bars. Full scale
  corresponds to the firmware's `i16` range (32767 counts).
- **Orientation** — absolute `RX/RY/RZ` Euler angles displayed in degrees
  (±180°). The sources integrate the firmware's relative degree increments and
  wrap each angle to `(-180, 180]`.
- **Calibration** — the **Calibrate orientation** button calls
  `CalibrateOrientationModule` through a connected daemon (gRPC) source. It
  shows progress and the outcome; direct HID and Demo sources disable the
  button. Remove the ball and hold the controller still during the ~2 s run.
- **Position health** — module state (`INIT`/`RUNNING`/`DEGRADED`/`FAILED`),
  fault/suspect/saturated/sustained-saturation sensor masks (`D1 = bit 0` …
  `D5 = bit 4`) and the `verified` flag. Streamed from `WatchPositionHealth` in
  daemon mode and from HID report 12 in direct USB mode.
- **Telemetry** — button bitfield (direct HID only), report rate, sample count,
  time since the last report and session uptime.
- **Log dock** — `WatchLogs` stream when connected to the daemon, or transport
  events and button changes in direct HID mode, with severity colours and a
  level filter (hidden by default, toggled with the **Logs** button).

Motion is smoothed with elapsed-time exponential smoothing
(`alpha = 1 - exp(-dt / 40 ms)`) and shortest-path angle interpolation, so
timing jitter or an irregular daemon report rate does not make the puck jump.

## Design of the visualization

Three options were considered:

| Option | Trade-off |
| --- | --- |
| `QOpenGLWidget` with a hand-written renderer | Most flexible, but adds shader/GL state management and a large amount of code for a prototype |
| Qt Quick 3D | Best long-term 3D result, but requires the Quick3D module and a QML scene graph next to the Widgets UI |
| Isometric `QPainter` scene (chosen) | No extra Qt modules, builds on the stock Qt 6.4 install, easy to iterate, and the geometry is simple enough that a real 3D pipeline is unnecessary |

The scene uses an axonometric projection:

```
screen = ((x - y) * cos30, (x + y) * sin30 - z)
```

where `x, y ∈ [-1, 1]` are the normalized position and `z` is mapped to height.
The orientation triad is rotated with a `Rz * Ry * Rx` matrix and projected with
the same function. Everything is drawn with `QPainter` paths, gradients and
anti-aliasing; no assets or shaders are needed.

If the prototype later needs a full 3D scene (textured device, shadows,
free camera), the `DeviceView` widget is the only component that has to be
replaced. The telemetry layer and the side panel stay unchanged.

## Architecture

```
daemon (gRPC) ──┐
USB HID ────────┼─> TelemetrySource ──> MainWindow ──> DeviceView / Sparkline / cards / log
simulator ──────┘
```

- `telemetry.h` — `PositionSample`, `RotationSample` (absolute Euler degrees),
  `PositionHealthSample`, `LogLine` and the `TelemetrySource` interface
  (including `expectedPeriodMs()` for the watchdog and calibration requests).
  Position samples are normalized to `[-1, 1]` by the source, so widgets never
  deal with wire formats.
- `grpc_source.{h,cpp}` — wraps `SpatialClient`; subscribes to `RawPositions`,
  `RawRotations`, `WatchLogs` and `WatchPositionHealth`; integrates rotation
  deltas into degrees and reconnects each stream independently (normal stream
  completion reopens only that stream). It also runs orientation calibration
  requests. Compiled only when Qt Grpc/Protobuf are available.
- `hid_source.{h,cpp}` — direct USB HID transport over Linux `hidraw`; matches
  VID/PID and the Multi-Axis Controller usage, reads reports with
  `QSocketNotifier`, integrates rotation deltas, forwards health reports,
  coalesces 1 kHz samples to ~60 Hz and re-scans after a disconnect.
- `hid_report.{h,cpp}` — platform-independent parser for position report 1,
  23-byte rotation report 2, buttons report 3 and health report 12, unit tested
  without hardware.
- `rotation_integrator.{h,cpp}` — degree wrapping to `(-180, 180]` and relative
  delta accumulation with reset.
- `health.{h,cpp}` — health state labels/colours and sensor-mask formatting.
- `simulated_source.{h,cpp}` — deterministic Lissajous motion, healthy
  position-health samples and a scripted log stream for hardware-free work.
- `device_view.{h,cpp}` — the isometric scene, orientation triad and stale
  dimming.
- `sparkline.{h,cpp}` — rolling X/Y/Z trend.
- `main_window.{h,cpp}` — layout, cards, toolbar, log dock, source lifecycle,
  health card and telemetry watchdog.

## Build and run

A step-by-step installation and troubleshooting guide in Russian is available
in [INSTALL.md](INSTALL.md).

The base UI needs only Qt 6 Core/Gui/Widgets. CMake ≥ 3.21 and Ninja are
enough (the branch lowered the original 4.0 requirement).

```sh
cmake -S ui -B ui/build -G Ninja -DCMAKE_BUILD_TYPE=Debug
cmake --build ui/build
./ui/build/spatial-ui --hid        # direct USB HID
./ui/build/spatial-ui --demo       # simulator
```

Or via the repository `Makefile`:

```sh
make ui-build
make ui-hid                # direct USB HID, no daemon
make mock-daemon           # in another terminal
make ui-run                # connects to DAEMON_SOCKET (default spatial-daemon)
```

Useful options:

```sh
spatial-ui --socket my-daemon
spatial-ui --socket my-daemon --demo
spatial-ui --hid --screenshot shot.png    # save a window capture and exit
```

`SPATIAL_DAEMON_SOCKET` is honoured when `--socket` is omitted. The toolbar
source selector can switch between **Daemon (gRPC)**, **USB HID (direct)** and
**Demo (simulator)**; the socket field is only used in daemon mode. On Linux
builds without the Qt Grpc modules, **USB HID (direct)** is preselected so that
**Connect** immediately looks for the device.

### Direct USB HID mode

`--hid` or the **USB HID (direct)** source reads the controller without the
daemon and without Qt Grpc/Protobuf. It enumerates `/dev/hidraw*`, keeps only
the interface whose HID descriptor starts with the Generic Desktop /
Multi-Axis Controller usage, and parses the firmware reports from
`docking::reports`:

| Report ID | Payload | UI use |
| --- | --- | --- |
| 1 | `i16 x, y, z` (little-endian) | position |
| 2 | `i16 rx, ry, rz` (little-endian degree deltas) + `f32 qx, qy, qz, qw` (absolute quaternion) | orientation (deltas integrated; quaternion validated by parser) |
| 3 | `u32` button bitfield | **Buttons** field |
| 12 | `u8 system, fault_mask, suspect_mask, saturated_mask, sustained_saturation_mask, verified` | **POSITION HEALTH** card |

The device reports at ~1 kHz; the source coalesces to ~60 Hz before updating
the widgets. It re-scans every second, so plugging the device in after start
works, and it reports a missing device instead of failing silently. Firmware
logs are not available in this mode — the log dock only shows transport events
and button changes.

#### Permissions

`/dev/hidraw*` is usually root-only. Install the provided udev rule once:

```sh
sudo cp ui/udev/60-spatial-controller.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules
sudo udevadm trigger
# unplug and replug the controller
```

The rule matches VID `0xC0DE` / PID `0xCAFE` and grants the active desktop
session access (`TAG+="uaccess"`) or the `plugdev` group. If the app still
reports *No permission for /dev/hidraw\**, check `ls -l /dev/hidraw*` and your
group membership (`sudo usermod -aG plugdev "$USER"`, then log in again).

Run the parser tests without hardware:

```sh
ctest --test-dir ui/build -R hid_report --output-on-failure
```

### Enabling the live daemon transport

`grpc_source.cpp` is compiled only when CMake finds all of
`Qt6::Grpc`, `Qt6::Protobuf`, `Qt6::ProtobufWellKnownTypes` and
`Qt6::Network`. Ubuntu 24.04 ships Qt 6.4.2 **without** the Grpc/Protobuf
modules, so on that machine the app selects USB HID by default and shows an
explanation if **Daemon** is chosen. The daemon uses Linux abstract Unix
sockets (`unix-abstract:`), which QtGrpc only supports starting with **Qt
6.10**; older QtGrpc builds only implement `unix:` for filesystem sockets and
fail at runtime with `Network error occurred`. Use a Qt >= 6.10 installation
that includes the Grpc and Protobuf modules (for example the Qt online
installer) and configure; CMake prints why the gRPC transport is disabled when
the modules are missing or older. Direct HID and Demo modes are always
available.

## Next step: faults and remaining calibration controls in the UI

The daemon contract exposes sensor faults (`WatchFaults`/`ActiveFaults`),
position health (`WatchPositionHealth`, already rendered by the health card),
calibration RPCs (`CalibrateOrientationModule`, `CalibrateShiftModule`),
calibration-profile upload/download and device reset; `SpatialClient` wraps
these RPCs. Orientation calibration is wired to the **Calibration** card in
daemon mode.

Still not consumed by the visualizer:

- subscribe to `WatchFaults` and colour the sensor overlays from active faults
  (for example cyan = OK, amber = faulted suspect, red = active fault);
- show a detailed active-fault summary beyond the position-health masks;
- add controls for shift calibration, calibration-profile upload/download and
  device reset.

The shift module still computes a richer health model than the contract
exposes, so extended masks can be added later without changing this flow.

## Notes and limitations

- The report (`termpapers/02_platform.typ`, `03_justification.typ`) describes a
  Qt app that reads HID reports through `hidapi`. The `host-integration` branch
  deliberately inserts the Rust daemon and gRPC in between. This prototype
  follows the branch architecture (daemon → gRPC → Qt) and additionally offers
  a direct `hidraw` source for machines without the Qt Grpc modules.
- The daemon contract does not expose the button bitfield yet, so buttons only
  appear in direct HID mode. Position health and faults are in `daemon.proto`;
  the health card consumes position health and the Calibration card invokes
  `CalibrateOrientationModule`, while `WatchFaults`, shift calibration,
  calibration-profile and reset RPCs are not rendered or called by the UI yet.
- The log dock is hidden by default to keep the control panel compact; the
  **Logs** button and **View → Daemon log** action toggle it.
