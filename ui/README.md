# Spatial Qt/C++ client

Qt 6 gRPC client for the Spatial controller daemon. The daemon is reached over
a Unix domain socket. The generated QtGrpc stubs are used unchanged; the only
custom piece is a small channel that fixes Unix-socket handling in QtGrpc.

## Requirements

- CMake 4 and Ninja
- A C++23 compiler
- Qt 6.12 with the Grpc, Protobuf, Network, and Test modules
- Rust/Cargo, used to build the mock daemon for the integration tests

The distribution currently ships `qt6-grpc` 6.12.1 together with
`qt6-base` 6.12.0. QtGrpc 6.12.1 links against private QtCore symbols tagged
with the exact 6.12.1 patch version, so linking against the system QtCore
6.12.0 fails. `tools/setup-qt6121.sh` extracts the matching `qt6-base` 6.12.1
package into a local prefix and reuses the installed QtGrpc/Protobuf CMake
packages from there.

## Build

From the repository root:

```sh
make qt6121-setup
make ui-configure
make ui-build
```

`make qt6121-setup` only needs to be run once per prefix. The default prefix is
`/tmp/opencode/qt6121`; override `QT6121_PREFIX` or the other `UI_*` variables
in the `Makefile` to use a different Qt installation.

The equivalent manual configure step is:

```sh
cmake -S ui -B ui/build-qt6121 -G Ninja \
    -DCMAKE_BUILD_TYPE=Debug \
    -DCMAKE_PREFIX_PATH="/tmp/opencode/qt6121/usr;/usr" \
    -DQt6_DIR=/tmp/opencode/qt6121/usr/lib/cmake/Qt6
cmake --build ui/build-qt6121
```

## Run

Start the daemon from the repository root. Use the real daemon when the USB
device is connected, or the mock daemon for development without hardware:

```sh
cargo run -p client --bin spatial-daemon -- /tmp/spatial-daemon.sock
# or:
cargo run -p client --bin mock_daemon -- /tmp/spatial-daemon.sock
```

Then run the client:

```sh
LD_LIBRARY_PATH=/tmp/opencode/qt6121/usr/lib \
    ./ui/build-qt6121/spatial-ui --socket /tmp/spatial-daemon.sock --count 2
```

The socket can also be supplied through `SPATIAL_DAEMON_SOCKET`. In a
non-interactive shell Qt may suppress `qInfo()` output; set
`QT_ASSUME_STDERR_HAS_CONSOLE=1` if no output is shown.

## Tests

```sh
make ui-test
```

or, after building:

```sh
LD_LIBRARY_PATH=/tmp/opencode/qt6121/usr/lib \
    ctest --test-dir ui/build-qt6121 --output-on-failure
```

The test executable starts the Rust mock daemon itself.

## Unix-domain socket channel

QtGrpc 6.12.1's `QGrpcHttp2Channel` has a Unix-socket issue: it derives the
HTTP/2 `:authority` pseudo-header from the URL host, but uses `host + path` as
the `QLocalSocket` server name. A Unix socket URL therefore either has an empty
authority, which tonic rejects with a protocol error, or a non-empty host that
corrupts the filesystem socket path.

`SpatialLocalChannel` connects `QLocalSocket` directly to the socket path and
sends `:authority: localhost` while keeping the generated client and the
regular `QGrpcCallReply` / `QGrpcServerStream` API. It uses QtNetwork's private
HTTP/2 classes (`QHttp2Connection`), so it is tied to the exact Qt build it is
compiled against. This is why the build uses the matching local Qt 6.12.1
prefix instead of mixing distribution Qt libraries.
