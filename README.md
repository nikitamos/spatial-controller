# Spatial 6-DoF controller

> [!NOTE]
> This is a university project, done in collaboration
> with @loliwasd.

The goal of the project is to develop a 6-DoF input device
that will allow the user to manipulate the camera and objects
in 3D modeling software, such as Blender.

## Status: Work-in-progress

## Prerequisites
This section describes the software which is required to build
different parts of the project.
Currently client-side modules works only on Unix.

### Device firmware
1. Rust & Cargo 1.98+
2. probe-rs
2. C compiler supporting the `thumbv7em-none-eabihf` target.
3. Standard C library headers for the `thumbv7em-none-eabihf`.

### Host daemon
1. Rust & Cargo 1.98+
2. protoc

### Blender plugin
1. uv
2. protoc

### UI Control Panel
1. C++23-compatible compiler (preferable Clang)
2. CMake 3.21+
3. Qt6, including the following modules:
   - Core
   - Gui
   - Widgets
4. Optional, required for live daemon telemetry and the integration test:
   - Grpc
   - Network
   - Protobuf
   - ProtobufWellKnownTypes
   - Test
5. protoc (only for the optional Grpc/Protobuf modules)


## Quickstart on Linux
For convenience, most development commands are defined in the `Makefile`.
Refer to the `make help` command for the full list available commands.
Some of the common commands are give in the table below.
| Command            | Description                                |
|--------------------|--------------------------------------------|
| `device-run`       | Build device firmware and flush the device |
| `daemon-run`       | Run the daemon |
| `mock-daemon`      | Run the mock daemon |
| `ui-build`         | Build UI (using CMake) |
| `compile_commands` | Creates symlink to CMake-generated `compile_commands.json` in the repository root |
| `test`             | Run all tests |

Device compilation uses Clang with GCC headers to compile C code.
This can be overridden using the `DEVICE_CC` and `DEVICE_CFLAGS` environment
variables.

## Device logs

The daemon collects `defmt` logs from the device when the firmware is built with
USB logging (`make device-build-usb`) and flashed, and when the daemon can find
the firmware ELF (by default
`device/target/thumbv7em-none-eabihf/debug/spatial`; override with
`SPATIAL_FIRMWARE_ELF`). The log collector runs in the background and reconnects
when the device appears; device entries and the daemon startup entry are exposed
through the `WatchLogs` and `LastLog` gRPC calls. See
[`contracts/README.md`](contracts/README.md#logs) for filtering and the
`SPATIAL_LOG_PORT` / `SPATIAL_LOG_BAUD` options.

## Blender add-on
> [!WARNING]
> This section was entirely written by AI

The add-on in `blender/addon/spatial_controller` consumes the daemon's
`RawRotations` and `RawPositions` gRPC streams. It rotates and shifts (moves)
the selected objects with the device and stops on `Esc`; it no longer opens the
USB HID device directly. Translation uses the shift module's absolute position
with the same scaling as `position-script.py` (full scale 10 mm × sensitivity
30, Z inverted for Blender's Z-up axes).

1. Install the Python client and its gRPC dependencies (from the repository
   root):
   ```sh
   uv sync --project blender
   ```
2. Symlink the add-on into Blender's user add-ons directory. Adjust the Blender
   version if needed:
   ```sh
   ln -s "$PWD/blender/addon/spatial_controller" \
       "$HOME/.config/blender/5.3/scripts/addons/spatial_controller"
   ```
3. Start the daemon (`make daemon-run`) or the hardware-free mock daemon
   (`make mock-daemon`).
4. In Blender, enable **Spatial Controller** in
   `Edit > Preferences > Add-ons`, select one or more objects, then use
   `3D View > Sidebar > Spatial > Start Rotation` / `Start Shift` or the
   matching `Object > Spatial Controller Rotate` / `Spatial Controller Shift`
   menu entries. Rotation and shift can run at the same time for 6-DoF motion.

The shift full scale, sensitivity, and Z inversion can be adjusted in the
add-on preferences or directly in the Spatial sidebar panel. The default values
match `position-script.py`.

The daemon socket is the abstract name used by the other clients. It defaults
to `spatial-daemon` and can be changed in the add-on preferences or with
`SPATIAL_DAEMON_SOCKET`. If the add-on was copied instead of symlinked, point
`SPATIAL_BLENDER_SRC` at `blender/src` and
`SPATIAL_BLENDER_SITE_PACKAGES` at the matching `grpcio` installation. The
virtual environment must be built for the Python version bundled with Blender;
use `uv sync --project blender --python <version>` if they differ.

## Repository layout
The repository is split into two VS Code (as well as Cargo) workspaces:
one for device and one for the host development.
For device development, open the `device.code-workspace`,
and for host development, open the `host.code-workspace`
using the `File > Open Workspace from File` menu.

| Path | Contents |
| --- | --- |
| `contracts/` | gRPC service and message definitions |
| `client/` | Host-side gRPC service |
| `blender/` | Python client for Blender integrations |
| `ui/` | Qt 6 C++ client |
| `device/` | Embedded firmware |
| `shift-core/` | Host-testable `no_std` position filter, shift math and diagnostics |
| `docking/` | Interface between device and the host |
