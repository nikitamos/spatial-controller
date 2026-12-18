# AGENTS.md

Guidance for AI coding agents working in this repository.

## Project overview

Spatial is a 6-DoF input device project:

- STM32F411 firmware reads magnetometer/encoder data and exposes it as USB HID.
- A host daemon polls the HID device and serves a gRPC API over **abstract Unix
  domain sockets**.
- Two clients consume that API: a Python package for Blender and a Qt 6 C++ UI.

The host side is Linux/Unix-only. Abstract sockets are a Linux feature.

## Repository layout

| Path | Contents |
| --- | --- |
| `contracts/` | Single source of truth: `daemon.proto` |
| `client/` | Host Rust crate: daemon, mock daemon, defmt log collector |
| `docking/` | `no_std` shared HID report types and descriptor |
| `shift-core/` | `no_std` host-testable position filter, shift calibration math and health diagnostics |
| `device/` | Embedded firmware; **separate Cargo workspace** |
| `blender/` | Python gRPC client (`spatial_blender`) |
| `ui/` | Qt 6 / C++23 client (`spatial_client`, `spatial-ui`) |
| `Makefile` | Primary entry point for build/test/run commands |

The repository has two Cargo workspaces:

- Root workspace: `client`, `docking`, `shift-core` (host).
- `device/` workspace: `spatial` (firmware), `tle493d` (sensor driver);
  `spatial` path-depends on `../shift-core`.

Root `cargo` commands do **not** build the firmware. Use the `Makefile` or pass
`--manifest-path=device/spatial/Cargo.toml`.

## Prerequisites

- Rust toolchain is pinned by `rust-toolchain.toml` (1.98.1, includes
  `rustfmt` and `clippy`, and the `thumbv7em-none-eabihf` target).
- `protoc` for Rust and Python protobuf generation.
- `uv` for Python.
- CMake 3.21+, Ninja, and Qt 6 (Core, Gui, Widgets). Grpc, Network,
  Protobuf, ProtobufWellKnownTypes and Test are optional; without them the Qt
  UI builds in simulator-only mode and the gRPC integration test is skipped.
- `probe-rs` and a C compiler with ARM headers for firmware.

## Common commands

Prefer `make` targets; run `make help` for the full list.

| Command | Purpose |
| --- | --- |
| `make test` | Run Rust, Python, and Qt test suites |
| `make host-test` | `cargo test --workspace` |
| `make python-test` | Regenerate Python stubs, then run pytest |
| `make ui-test` | Build the UI, then run CTest |
| `make daemon` | Build all host `client` binaries |
| `make daemon-run` | Run the real daemon |
| `make mock-daemon` | Run the hardware-free mock daemon |
| `make ui-run` | Run the Qt UI against `DAEMON_SOCKET` |
| `make python-protos` | Regenerate Python protobuf/gRPC stubs |
| `make device-build` | Build firmware |
| `make device-build-usb` | Build firmware with USB logging enabled |
| `make device-run` | Build, flash, and run firmware via `probe-rs` |
| `make device-attach` | Attach `probe-rs` to the device |
| `make compile_commands` | Symlink CMake `compile_commands.json` to repo root |

Useful focused commands:

```sh
cargo build -p client --bin mock_daemon
cargo test --workspace
cd blender && uv run pytest
cmake --build ui/build
ctest --test-dir ui/build --output-on-failure
```

## Transport: abstract Unix sockets

The daemon and all clients use Linux abstract sockets, not filesystem socket
paths.

- Rust default: `client::DEFAULT_SOCKET_PATH = "\0spatial-daemon"`.
- The NUL prefix is the abstract-namespace marker. Tokio treats a path starting
  with NUL as an abstract address on Linux.
- `client::abstract_socket_path()` prefixes a plain CLI name with NUL. Daemon
  binaries accept a logical name such as `spatial-daemon`, not
  `/tmp/daemon.sock`.
- Python maps a plain name to `unix-abstract:<name>`.
- Qt maps a plain name to `unix-abstract://<name>`.
- `SPATIAL_DAEMON_SOCKET` is honored by the Rust daemons and the Qt UI.
- Python's gRPC channel sets `grpc.default_authority=localhost`; without a valid
  HTTP/2 authority the server rejects streams with `PROTOCOL_ERROR`.

Tests must use abstract socket names and must not create socket files. The test
suites generate unique names (UUID/PID) so they can run in parallel.

Do not reintroduce filesystem socket handling (`/tmp/*.sock`, `remove_file`,
`QFile::exists`, etc.).

## Architecture notes

- `client/src/daemon.rs`: real daemon; starts the HID controller poller and
  serves gRPC.
- `client/src/service.rs`: tonic service; bridges broadcast channels to streaming
  RPCs.
- `client/src/mock.rs`: deterministic mock service used by all client tests.
- `client/src/logs.rs`: shared `defmt` log reader/decoder for the standalone
  `client` binary and the daemon's background device-log collector. Configured
  by `SPATIAL_FIRMWARE_ELF`, `SPATIAL_LOG_PORT`, and `SPATIAL_LOG_BAUD`.
- Controller polling runs on a dedicated thread and publishes `Position` /
  `Rotation` events through `tokio::sync::broadcast` channels.
- HID report semantics: report 2 carries relative Euler-degree increments
  plus an absolute quaternion (first valid sample has zero deltas; clients
  integrate and wrap angles to `(-180, 180]`); report 12 carries position
  health (`state`, masks, `verified`); reports 8/10 carry the orientation
  offsets plus `shift_d1`..`shift_d5` and `shift_valid`.
- Shift calibration stores five quiescent ADC offsets D1–D5 and an explicit
  `shift_valid`; old profiles with `shift_valid = false` mean "shift not
  calibrated", not zero offsets.
- `docking` and `shift-core` are `#![no_std]`. Do not add `std` dependencies
  there. `shift-core` holds pure position/shift/diagnostics logic so it can be
  unit-tested on the host; firmware re-exports thin wrappers around it.
- Position-module health: electrical/range failures map to
  `SENSOR_OUT_OF_RANGE`, diagnostic failures (rough noise/stuck sensor) to
  `INVALID_DATA`; sustained saturation is
  tracked separately and degrades the affected sensor after five frames. One
  unavailable sensor holds affected axes (`DEGRADED`), two or more force
  position to zero (`FAILED`).
- UI rotation samples are absolute integrated Euler degrees; `grpc_source`
  and `hid_source` integrate report deltas and reset the accumulator on
  connection/stream loss. Python's `RotationAccumulator` consumes the same
  relative deltas without wrapping. The UI shows a position-health card and
  runs a telemetry watchdog (`max(3·period, 300 ms)` stale,
  `max(10·period, 1500 ms)` lost) that reconnects the source. gRPC streams
  reconnect independently; normal stream completion is not fatal.
- USB VID/PID: `0xC0DE` / `0xCAFE`.
- Proto package/service: `some.spatial.daemon.SpatialControllerDaemon`.

## Generated code

- Rust gRPC stubs are generated at build time by `client/build.rs` into
  `OUT_DIR`; included in `client/src/lib.rs`. Never edit them.
- Qt protobuf/gRPC sources are generated by CMake via `qt_add_protobuf` and
  `qt_add_grpc`. Never edit build output.
- Python stubs in `blender/src/spatial_blender/proto/` **are committed**.
  Regenerate them with `make python-protos` after editing `contracts/daemon.proto`
  and commit the updated files.

## Changing the gRPC API

1. Edit `contracts/daemon.proto`.
2. Implement the method in `client/src/service.rs`.
3. Implement deterministic stub data in `client/src/mock.rs` for tests.
4. Rebuild Rust (`cargo build -p client`), which regenerates stubs.
5. Run `make python-protos` and commit the generated Python files.
6. Update the Qt wrapper (`ui/src/spatial_client.{h,cpp}`) and its test.
7. Implement/update the Qt source (`grpc_source`) and stream test where needed.
8. Run `make test`.

Keep field numbers and enum values backward compatible. Wire structs currently
use `int32` in protobuf even though firmware reports are `i16`.

## Style and hygiene

- Format Rust with `cargo fmt --all`; keep `cargo clippy` warning-free.
- Match surrounding C++/Python style; there is no enforced formatter config for
  those languages.
- Use Conventional Commit prefixes seen in history: `feat:`, `fix:`, `chore:`.
- Do not commit build artifacts: `target/`, `device/target/`, `ui/build*/`,
  `blender/.venv/`, `compile_commands.json`.
- Do not add hardware-dependent code paths to tests; use the mock daemon for
  integration tests and pure parser/logic tests for the UI.
- Firmware builds use Clang with GCC headers; override with `DEVICE_CC` /
  `DEVICE_CFLAGS` if needed.

## Gotchas

- `DEFAULT_SOCKET_PATH` contains a NUL byte. Do not log it directly; use the
  plain name (the daemon binaries strip the prefix for logs).
- The root workspace excludes `device/`; plain `cargo build` will not compile
  firmware.
- `device/.cargo/config.toml` names a default target, but the Makefile passes
  `thumbv7em-none-eabihf` explicitly. Use the Makefile for firmware.
- The `client` binary (`make host-run`) is the `defmt` log reader, not the
  daemon. The daemon binary is `spatial-daemon`.
- Some comments/docs may still say "filesystem socket"; trust the abstract
  transport described above.
