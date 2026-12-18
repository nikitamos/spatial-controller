"""Background reader for the daemon's absolute position stream.

The daemon publishes the firmware's ``Position`` HID report as
:class:`~spatial_blender.proto.daemon_pb2.RawPosition`. The values are
absolute, zeroed and normalized by the firmware, so only the latest sample is
needed to place an object. :class:`PositionStream` reads the blocking gRPC
iterator in a background thread and keeps the latest normalized sample in a
:class:`PositionAccumulator` for the Blender UI thread to consume.
"""

from __future__ import annotations

import threading
from collections.abc import Iterator
from typing import Protocol

import grpc

from .client import SpatialClient
from .proto import daemon_pb2

#: Full-scale value of the firmware's ``i16`` position fields.
FULL_SCALE_I16 = 32767.0

#: Displacement in meters represented by the full position range.
DEFAULT_FULL_SCALE = 0.010

#: Multiplier matching the reference position script.
DEFAULT_SENSITIVITY = 30.0


class PositionLike(Protocol):
    """The subset of ``RawPosition`` used by the accumulator."""

    raw_x: int
    raw_y: int
    raw_z: int


def normalize_axis(value: int | float) -> float:
    """Scale one wire axis to the firmware's ``[-1, 1]`` position range.

    The protobuf field is ``int32`` even though the firmware reports an
    ``i16``; clamping also protects against synthetic values such as the mock
    daemon's continuously growing coordinates.
    """

    return max(-1.0, min(1.0, value / FULL_SCALE_I16))


def position_offset(
    position: tuple[float, float, float],
    *,
    full_scale: float = DEFAULT_FULL_SCALE,
    sensitivity: float = DEFAULT_SENSITIVITY,
    invert_z: bool = True,
) -> tuple[float, float, float]:
    """Convert a normalized position into a Blender-space displacement.

    The firmware increases ``Z`` when the handle is pressed down, while
    Blender's ``Z`` axis points up, so ``Z`` is inverted by default. The math
    matches ``position-script.py``: ``axis / 32767 * full_scale * sensitivity``.
    """

    x, y, z = position
    scale = full_scale * sensitivity
    sign_z = -1.0 if invert_z else 1.0
    return (x * scale, y * scale, z * scale * sign_z)


class PositionAccumulator:
    """Thread-safe holder for the latest normalized position sample."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._latest: tuple[float, float, float] | None = None

    def add(self, x: float, y: float, z: float) -> None:
        with self._lock:
            self._latest = (
                normalize_axis(x),
                normalize_axis(y),
                normalize_axis(z),
            )

    def add_position(self, position: PositionLike) -> None:
        self.add(position.raw_x, position.raw_y, position.raw_z)

    def take(self) -> tuple[float, float, float] | None:
        """Return the latest sample since the previous call, if any."""

        with self._lock:
            latest = self._latest
            self._latest = None
            return latest

    def clear(self) -> None:
        with self._lock:
            self._latest = None


class PositionStream:
    """Consume ``RawPositions`` in a background thread.

    ``error`` is set to a human-readable message if the stream fails. A clean
    ``stop()`` does not set an error, even though cancelling a gRPC stream
    raises ``RpcError`` internally.
    """

    def __init__(
        self,
        socket_path: str | None = None,
        *,
        accumulator: PositionAccumulator | None = None,
        connect_timeout: float = 5.0,
    ) -> None:
        self.accumulator = accumulator or PositionAccumulator()
        self._socket_path = socket_path
        self._connect_timeout = connect_timeout
        self._lock = threading.Lock()
        self._stop = threading.Event()
        self._thread = threading.Thread(
            target=self._run,
            name="spatial-position-stream",
            daemon=True,
        )
        self._client: SpatialClient | None = None
        self._stream: Iterator[daemon_pb2.RawPosition] | None = None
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
            raise RuntimeError("position stream is already running")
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

                stream = client.raw_positions(timeout=None)
                with self._lock:
                    self._stream = stream
                    self._connected = True
                if self._stop.is_set():
                    stream.cancel()
                    return

                for position in stream:
                    if self._stop.is_set():
                        break
                    self.accumulator.add_position(position)
                    with self._lock:
                        self._samples += 1

                if not self._stop.is_set():
                    self._set_error("daemon closed the position stream")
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
                self._set_error(f"position stream failed: {exc}")
        finally:
            with self._lock:
                self._connected = False
                self._stream = None
                self._client = None
