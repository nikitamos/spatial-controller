# Spatial Blender client

Python client for the Spatial controller gRPC daemon. The daemon speaks gRPC
over a Unix domain socket.

## Setup

```sh
cd blender
uv sync
uv run python scripts/generate_protos.py
```

The generated `*_pb2.py` modules are written into
`src/spatial_blender/proto/` and are checked in for convenience. Regenerate
them whenever `contracts/daemon.proto` changes. From the repository root,
`make python-test` performs the generation and test run in one step.

## Usage

Start the daemon from the repository root. Use the real daemon when the USB
device is connected, or the mock daemon for development without hardware:

```sh
cargo run -p client --bin spatial-daemon -- /tmp/spatial-daemon.sock
# or:
cargo run -p client --bin mock_daemon -- /tmp/spatial-daemon.sock
```

Then run the client:

```sh
uv run spatial-blender --socket /tmp/spatial-daemon.sock last-log
uv run spatial-blender --socket /tmp/spatial-daemon.sock watch-logs --min-severity info
uv run spatial-blender --socket /tmp/spatial-daemon.sock rotations
uv run spatial-blender --socket /tmp/spatial-daemon.sock positions
```

The socket can also be supplied through `SPATIAL_DAEMON_SOCKET`.

The client sets `grpc.default_authority=localhost` for Unix-socket channels.
Without an explicit authority, gRPC derives it from the socket path, which is
not a valid HTTP/2 authority and is rejected by the Rust daemon.

## Tests

The integration tests build and start the Rust mock daemon automatically:

```sh
uv run pytest
```
