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
2. CMake 4.0+
3. Qt6, including the following modules:
   - Core
   - Grpc
   - Network
   - Protobuf
   - ProtobufWellKnownTypes
   - Test
4. protoc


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
| `docking/` | Interface between device and the host |
