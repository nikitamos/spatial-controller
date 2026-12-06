"""Python client for the Spatial controller gRPC daemon."""

from __future__ import annotations

import os
from collections.abc import Iterator
from types import TracebackType

import grpc
from google.protobuf import empty_pb2

from .proto import daemon_pb2, daemon_pb2_grpc

DEFAULT_SOCKET_PATH = "/tmp/spatial-daemon.sock"

#: Environment variable consulted when no explicit socket path is provided.
SOCKET_ENV_VAR = "SPATIAL_DAEMON_SOCKET"


def default_socket_path() -> str:
    return os.environ.get(SOCKET_ENV_VAR, DEFAULT_SOCKET_PATH)


def socket_target(socket_path: str) -> str:
    """Convert a filesystem socket path into a gRPC target string."""

    if socket_path.startswith(("unix:", "unix-abstract:")):
        return socket_path

    path = os.path.abspath(socket_path)
    return f"unix://{path}"


class SpatialClient:
    """Blocking client for :class:`SpatialControllerDaemon`."""

    def __init__(
        self,
        socket_path: str | None = None,
        *,
        channel: grpc.Channel | None = None,
    ) -> None:
        self._owns_channel = channel is None
        if channel is None:
            # gRPC derives the HTTP/2 ``:authority`` from the target. For a
            # Unix socket the target is a filesystem path, which is not a valid
            # authority and makes the server reject the stream with
            # PROTOCOL_ERROR. Set an explicit, valid authority instead.
            channel = grpc.insecure_channel(
                socket_target(socket_path or default_socket_path()),
                options=(("grpc.default_authority", "localhost"),),
            )
        self._channel = channel
        self._stub = daemon_pb2_grpc.SpatialControllerDaemonStub(channel)

    def close(self) -> None:
        if self._owns_channel:
            self._channel.close()

    def __enter__(self) -> SpatialClient:
        return self

    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc_value: BaseException | None,
        traceback: TracebackType | None,
    ) -> None:
        self.close()

    def wait_ready(self, timeout: float = 5.0) -> None:
        grpc.channel_ready_future(self._channel).result(timeout=timeout)

    def last_log(self, timeout: float = 5.0) -> daemon_pb2.LogEntry:
        return self._stub.LastLog(empty_pb2.Empty(), timeout=timeout)

    def watch_logs(
        self,
        min_severity: int = daemon_pb2.LOG_SEVERITY_TRACE,
        timeout: float = 5.0,
    ) -> Iterator[daemon_pb2.LogEntry]:
        request = daemon_pb2.LogFilter(min_severity=min_severity)
        return self._stub.WatchLogs(request, timeout=timeout)

    def raw_rotations(self, timeout: float = 5.0) -> Iterator[daemon_pb2.RawRotation]:
        return self._stub.RawRotations(empty_pb2.Empty(), timeout=timeout)

    def raw_positions(self, timeout: float = 5.0) -> Iterator[daemon_pb2.RawPosition]:
        return self._stub.RawPositions(empty_pb2.Empty(), timeout=timeout)
