# Spatial visualizer (Qt 6 prototype)

Prototype control panel for the Spatial 6-DoF controller. It consumes the
daemon telemetry (`RawPositions`, `RawRotations`, `WatchLogs`) and renders the
device state in a single window.

![Visualizer prototype](docs/visualizer.png)

## What the interface shows

- **Device view** — an isometric scene with the 2×2 Hall-sensor array, the
  central Z sensor, the moving magnet puck, its height above the plate, a
  fading motion trail, and the orientation triad reported by the orientation
  module.
- **Connection** — transport, abstract socket name, state pill and a short
  diagnostic line. The client reconnects automatically after a daemon restart.
- **Position** — normalized X/Y/Z values with centre-origin bars. Full scale
  corresponds to the firmware's `i16` range (32767 counts).
- **Orientation** — raw `RX/RY/RZ` values converted to an approximate
  ±180° scale. The exact convention belongs to the orientation module; the UI
  only needs relative changes.
- **Telemetry** — report rate, sample count, time since the last report and
  session uptime.
- **Daemon log** — `WatchLogs` stream with severity colours and a level filter
  (hidden by default, toggled with the **Logs** button).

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
daemon (gRPC) ─┐
               ├─> TelemetrySource ──> MainWindow ──> DeviceView / Sparkline / cards / log
simulator ─────┘
```

- `telemetry.h` — `PositionSample`, `RotationSample`, `LogLine` and the
  `TelemetrySource` interface. Samples are normalized to `[-1, 1]` by the
  source, so widgets never deal with wire formats.
- `grpc_source.{h,cpp}` — wraps `SpatialClient`; subscribes to the three
  streams and reconnects on failure. Compiled only when Qt Grpc/Protobuf are
  available.
- `simulated_source.{h,cpp}` — deterministic Lissajous motion and a scripted
  log stream for hardware-free work.
- `device_view.{h,cpp}` — the isometric scene.
- `sparkline.{h,cpp}` — rolling X/Y/Z trend.
- `main_window.{h,cpp}` — layout, cards, toolbar, log dock and source
  lifecycle.

## Build and run

The base UI needs only Qt 6 Core/Gui/Widgets. CMake ≥ 3.21 and Ninja are
enough (the branch lowered the original 4.0 requirement).

```sh
cmake -S ui -B ui/build -G Ninja -DCMAKE_BUILD_TYPE=Debug
cmake --build ui/build
./ui/build/spatial-ui --demo
```

Or via the repository `Makefile`:

```sh
make ui-build
make mock-daemon           # in another terminal
make ui-run                # connects to DAEMON_SOCKET (default spatial-daemon)
```

Useful options:

```sh
spatial-ui --socket my-daemon --demo
spatial-ui --demo --screenshot shot.png   # save a window capture and exit
```

`SPATIAL_DAEMON_SOCKET` is honoured when `--socket` is omitted.

### Enabling the live daemon transport

`grpc_source.cpp` is compiled only when CMake finds all of
`Qt6::Grpc`, `Qt6::Protobuf`, `Qt6::ProtobufWellKnownTypes` and
`Qt6::Network`. Ubuntu 24.04 ships Qt 6.4.2 **without** the Grpc/Protobuf
modules, so on that machine the app automatically falls back to Demo mode and
shows an explanation when **Connect** is pressed. Use a Qt installation that
includes the Grpc and Protobuf modules (for example the Qt online installer)
and reconfigure; CMake prints
`building the visualizer in simulator-only mode` when they are missing.

## Next step: sensor diagnostics in the UI

The shift module already computes a rich health model
(`SystemState`, per-sensor `SensorState`, fault/suspect/saturated masks,
`verified`), but `contracts/daemon.proto` does not expose it yet. A small
contract extension would let the UI colour S1–S5 and show real degradation:

```proto
enum SensorState {
  SENSOR_STATE_INIT = 0;
  SENSOR_STATE_OK = 1;
  SENSOR_STATE_SUSPECT = 2;
  SENSOR_STATE_FAULTED = 3;
  SENSOR_STATE_RECOVERING = 4;
}

enum SystemState {
  SYSTEM_STATE_INIT = 0;
  SYSTEM_STATE_RUNNING = 1;
  SYSTEM_STATE_DEGRADED = 2;
  SYSTEM_STATE_FAILED = 3;
}

message Diagnostics {
  SystemState system = 1;
  repeated SensorState sensors = 2;
  uint32 fault_mask = 3;
  uint32 suspect_mask = 4;
  uint32 saturated_mask = 5;
  bool verified = 6;
}

service SpatialControllerDaemon {
  // ...
  rpc WatchDiagnostics(google.protobuf.Empty) returns (stream Diagnostics);
}
```

`DeviceView::drawSensors()` would then take the sensor states and colour the
pads (cyan = OK, amber = suspect/degraded, red = faulted), and the Telemetry
card would show the system state instead of the placeholder note.

## Notes and limitations

- The report (`termpapers/02_platform.typ`, `03_justification.typ`) describes a
  Qt app that reads HID reports through `hidapi`. The `host-integration` branch
  deliberately inserts the Rust daemon and gRPC in between. This prototype
  follows the branch architecture (daemon → gRPC → Qt). A direct HID source
  could be added later as another `TelemetrySource` without touching the UI.
- Calibration commands (feature reports) are not part of `daemon.proto` yet,
  so the UI does not offer calibration controls.
- The log dock is hidden by default to keep the control panel compact; the
  **Logs** button and **View → Daemon log** action toggle it.
