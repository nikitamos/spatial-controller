# Spatial visualizer (Qt 6 prototype)

Prototype control panel for the Spatial 6-DoF controller. It consumes daemon
telemetry (`RawPositions`, `RawRotations`, `WatchLogs`), reads the device
directly over USB HID, or falls back to a simulator, and renders the device
state in a single window.

![Visualizer prototype](docs/visualizer.png)

## What the interface shows

- **Device view** — an isometric scene with the 2×2 Hall-sensor array, the
  central Z sensor, the moving magnet puck, its height above the plate, a
  fading motion trail, and the orientation triad reported by the orientation
  module.
- **Connection** — transport and endpoint (abstract socket, `/dev/hidrawN`, or
  `in-process`), state pill and a short diagnostic line. The client reconnects
  automatically after a daemon restart or a USB disconnect.
- **Position** — normalized X/Y/Z values with centre-origin bars. Full scale
  corresponds to the firmware's `i16` range (32767 counts).
- **Orientation** — raw `RX/RY/RZ` values converted to an approximate
  ±180° scale. The exact convention belongs to the orientation module; the UI
  only needs relative changes.
- **Telemetry** — button bitfield (direct HID only), report rate, sample count,
  time since the last report and session uptime.
- **Log dock** — `WatchLogs` stream when connected to the daemon, or transport
  events and button changes in direct HID mode, with severity colours and a
  level filter (hidden by default, toggled with the **Logs** button).

Motion is smoothed at 60 Hz in the view, so the low daemon report rate
(currently ~12 Hz) does not make the puck jump.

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

- `telemetry.h` — `PositionSample`, `RotationSample`, `LogLine` and the
  `TelemetrySource` interface. Samples are normalized to `[-1, 1]` by the
  source, so widgets never deal with wire formats.
- `grpc_source.{h,cpp}` — wraps `SpatialClient`; subscribes to the three
  streams and reconnects on failure. Compiled only when Qt Grpc/Protobuf are
  available.
- `hid_source.{h,cpp}` — direct USB HID transport over Linux `hidraw`; matches
  VID/PID and the Multi-Axis Controller usage, reads reports with
  `QSocketNotifier`, coalesces 1 kHz samples to ~60 Hz and re-scans after a
  disconnect.
- `hid_report.{h,cpp}` — platform-independent parser for report IDs 1–3, unit
  tested without hardware.
- `simulated_source.{h,cpp}` — deterministic Lissajous motion and a scripted
  log stream for hardware-free work.
- `device_view.{h,cpp}` — the isometric scene.
- `sparkline.{h,cpp}` — rolling X/Y/Z trend.
- `main_window.{h,cpp}` — layout, cards, toolbar, log dock and source
  lifecycle.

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
| 2 | `i16 rx, ry, rz` (little-endian) | orientation |
| 3 | `u32` button bitfield | **Buttons** field |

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
explanation if **Daemon** is chosen. Use a Qt installation that includes the
Grpc and Protobuf modules (for example the Qt online installer) and configure;
CMake prints `building the visualizer without the gRPC daemon transport` when
they are missing. Direct HID and Demo modes are always available.

## Next step: faults and calibration in the UI

The daemon contract on `master` now exposes sensor faults through `WatchFaults`
(states transitions, with the active set sent first) and `ActiveFaults`
(snapshot), including faulted module/sensor identifiers and fault kinds
(out of range, invalid data). It also exposes `CalibrateOrientationModule`,
`CalibrateShiftModule`, calibration-profile upload/download and device reset;
`SpatialClient` already wraps these RPCs.

The visualizer does not consume them yet. The natural integration is:

- subscribe to faults and feed `DeviceView::drawSensors()` so S1–S5 and the
  TLE/MLX sensors reflect real state (for example cyan = OK, amber = faulted
  suspect, red = active fault) instead of static colours;
- show the active fault summary in the Telemetry card;
- add calibration/profile controls that call the existing client wrappers.

The shift module still computes a richer health model than the contract
exposes, so extended masks can be added later without changing this flow.

## Notes and limitations

- The report (`termpapers/02_platform.typ`, `03_justification.typ`) describes a
  Qt app that reads HID reports through `hidapi`. The `host-integration` branch
  deliberately inserts the Rust daemon and gRPC in between. This prototype
  follows the branch architecture (daemon → gRPC → Qt) and additionally offers
  a direct `hidraw` source for machines without the Qt Grpc modules.
- The daemon contract does not expose the button bitfield yet, so buttons only
  appear in direct HID mode. Faults and calibration/profile RPCs are part of
  `daemon.proto` now, but the visualizer does not render or call them yet.
- Calibration is implemented over gRPC, but the UI does not offer calibration
  controls yet.
- The log dock is hidden by default to keep the control panel compact; the
  **Logs** button and **View → Daemon log** action toggle it.
