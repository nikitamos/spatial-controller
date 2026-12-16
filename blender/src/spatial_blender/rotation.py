"""Background reader for the daemon's relative-rotation stream.

The daemon publishes the firmware's ``Rotation`` HID report as
:class:`~spatial_blender.proto.daemon_pb2.RawRotation`. Each message carries
the rotation increment, in degrees, since the previous firmware sample. The
values are relative, so a consumer must not drop messages: rotating the device
while a Blender timer is busy would otherwise lose part of the motion.

:class:`RotationStream` runs the blocking gRPC iterator in a daemon thread and
accumulates every sample in a :class:`RotationAccumulator`. The UI thread drains
the accumulated delta at its own rate.
"""

from __future__ import annotations

import threading
from collections.abc import Iterator
from typing import Protocol

import grpc

from .client import SpatialClient
from .proto import daemon_pb2


class RotationLike(Protocol):
    """The subset of ``RawRotation`` used by the accumulator."""

    raw_x: int
    raw_y: int
    raw_z: int


class RotationAccumulator:
    """Thread-safe sum of rotation increments."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._x = 0.0
        self._y = 0.0
        self._z = 0.0

    def add(self, x: float, y: float, z: float) -> None:
        with self._lock:
            self._x += x
            self._y += y
            self._z += z

    def add_rotation(self, rotation: RotationLike) -> None:
        self.add(rotation.raw_x, rotation.raw_y, rotation.raw_z)

    def take(self) -> tuple[float, float, float]:
        """Return the accumulated delta and reset the accumulator."""

        with self._lock:
            delta = (self._x, self._y, self._z)
            self._x = 0.0
            self._y = 0.0
            self._z = 0.0
        return delta

    def clear(self) -> None:
        with self._lock:
            self._x = 0.0
            self._y = 0.0
            self._z = 0.0


class RotationStream:
    """Consume ``RawRotations`` in a background thread.

    ``error`` is set to a human-readable message if the stream fails. A clean
    ``stop()`` does not set an error, even though cancelling a gRPC stream
    raises ``RpcError`` internally.
    """

    def __init__(
        self,
        socket_path: str | None = None,
        *,
        accumulator: RotationAccumulator | None = None,
        connect_timeout: float = 5.0,
    ) -> None:
        self.accumulator = accumulator or RotationAccumulator()
        self._socket_path = socket_path
        self._connect_timeout = connect_timeout
        self._lock = threading.Lock()
        self._stop = threading.Event()
        self._thread = threading.Thread(
            target=self._run,
            name="spatial-rotation-stream",
            daemon=True,
        )
        self._client: SpatialClient | None = None
        self._stream: Iterator[daemon_pb2.RawRotation] | None = None
        self._connected = False
        self._samples = 0
        self._error: str | None = None

    @property
    def connected(self) -> bool:
        with self._lock:
            return self._connected

    @property
    def samples(self) -> int:
        with self._lock:
            return self._samples

    @property
    def error(self) -> str | None:
        with self._lock:
            return self._error

    def start(self) -> None:
        if self._thread.is_alive():
            raise RuntimeError("rotation stream is already running")
        self._thread.start()

    def stop(self, timeout: float = 0.5) -> None:
        """Stop the worker and cancel the gRPC stream."""

        self._stop.set()
        with self._lock:
            stream = self._stream
        if stream is not None:
            cancel = getattr(stream, "cancel", None)
            if cancel is not None:
                cancel()
        if self._thread.is_alive() and threading.current_thread() is not self._thread:
            self._thread.join(timeout)

    def _set_error(self, message: str) -> None:
        with self._lock:
            self._error = message

    def _run(self) -> None:
        try:
            with SpatialClient(self._socket_path) as client:
                with self._lock:
                    self._client = client
                client.wait_ready(timeout=self._connect_timeout)
                if self._stop.is_set():
                    return

                stream = client.raw_rotations(timeout=None)
                with self._lock:
                    self._stream = stream
                    self._connected = True
                if self._stop.is_set():
                    stream.cancel()
                    return

                for rotation in stream:
                    if self._stop.is_set():
                        break
                    self.accumulator.add_rotation(rotation)
                    with self._lock:
                        self._samples += 1

                if not self._stop.is_set():
                    self._set_error("daemon closed the rotation stream")
        except grpc.FutureTimeoutError:
            if not self._stop.is_set():
                self._set_error(
                    f"daemon is not reachable at {self._socket_path or 'default socket'}"
                )
        except grpc.RpcError as exc:
            if not self._stop.is_set():
                code = exc.code().name if exc.code() else "UNKNOWN"
                self._set_error(f"daemon stream failed ({code}): {exc.details()}")
        except Exception as exc:  # noqa: BLE001 - surfaced to the Blender UI
            if not self._stop.is_set():
                self._set_error(f"rotation stream failed: {exc}")
        finally:
            with self._lock:
                self._connected = False
                self._stream = None
                self._client = None
