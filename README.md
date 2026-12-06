# Spatial 6-DoF controller

> [!NOTE]
> This is a university project, done in collaboration
> with @loliwasd.

The goal of the project is to develop a 6-DoF input device
that will allow the user to manipulate the camera and objects
in 3D modeling software, such as Blender.

## Status: Work-in-progress

## Repository layout

| Path | Contents |
| --- | --- |
| `contracts/daemon.proto` | gRPC service and message definitions |
| `client/` | Rust daemon, host-side controller code, gRPC types, and mock daemon |
| `blender/` | Python client for Blender integrations |
| `ui/` | Qt 6 C++ client and command-line UI |
| `device/` | Embedded firmware |
| `docking/` | Shared report decoding |

## Host clients

Both host clients talk to the daemon over a Unix domain socket. The default
socket path is `/tmp/spatial-daemon.sock`; pass `--socket PATH` or set
`SPATIAL_DAEMON_SOCKET` to override it.

Start the real daemon, which opens the USB HID controller and streams its
reports and daemon logs over the socket:

```sh
make daemon-run
# or: cargo run -p client --bin spatial-daemon -- /tmp/spatial-daemon.sock
```

For development without the USB device, use the mock daemon instead:

```sh
make mock-daemon
./target/debug/mock_daemon /tmp/spatial-daemon.sock
```

The Python client is documented in [`blender/README.md`](blender/README.md)
and the C++/Qt client in [`ui/README.md`](ui/README.md).

Quick examples:

```sh
cd blender
uv sync
uv run spatial-blender --socket /tmp/spatial-daemon.sock last-log
# Regenerate the checked-in stubs after changing contracts/daemon.proto:
# uv run python scripts/generate_protos.py
```

```sh
make qt6121-setup
make ui-build
LD_LIBRARY_PATH=/tmp/opencode/qt6121/usr/lib \
    ./ui/build-qt6121/spatial-ui --socket /tmp/spatial-daemon.sock --count 2
```

## Tests

```sh
make host-test    # Rust tests, including mock and live-service round trips
make python-test  # generates Python stubs, then runs pytest
make ui-test      # builds and runs the QtTest integration suite
```

`make test` runs all three. `make ui-test` requires the local Qt 6.12.1 prefix
created by `make qt6121-setup`; the reason is explained in
[`ui/README.md`](ui/README.md).
