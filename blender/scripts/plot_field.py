#!/usr/bin/env python3
"""Plot the live magnetic field from both sensors.

The daemon streams the hard-iron-compensated field in each sensor's own frame.
Every sample is decomposed into

    Bn = Bz
    Bt = hypot(Bx, By)
    B  = |B|

and all three are drawn against time for the TLE493D and MLX90393. The x-axis
is relative to the newest sample, so the plot always shows the last
``--window`` samples.

Usage::

    uv run python scripts/plot_field.py
    uv run python scripts/plot_field.py --window 250

Close the window or press Ctrl-C to stop.
"""

from __future__ import annotations

import argparse
import math
import os
import sys
import threading
import time
from collections import deque
from dataclasses import dataclass

import grpc

from spatial_blender import SpatialClient
from spatial_blender.client import DEFAULT_SOCKET_PATH, SOCKET_ENV_VAR
from spatial_blender.proto import daemon_pb2

Vec3 = tuple[float, float, float]

#: Number of samples kept in the sliding window by default.
DEFAULT_WINDOW = 500

#: How often the matplotlib canvas is refreshed.
REFRESH_SECONDS = 0.02


@dataclass(frozen=True)
class Sample:
    """One field measurement pair, timestamped when it reached the host."""

    time: float
    tle: Vec3
    mlx: Vec3


def decompose(vector: Vec3) -> tuple[float, float, float]:
    """Split a field vector into ``(Bt, Bn, B)``.

    ``Bn`` is the signed Z component, ``Bt`` is the magnitude of the X/Y
    component, and ``B`` is the full vector magnitude.
    """

    bx, by, bz = vector
    return math.hypot(bx, by), bz, math.sqrt(bx * bx + by * by + bz * bz)


class FieldStream:
    """Read ``RotationMagneticField`` in a background thread.

    Samples are stored in a bounded deque so the plotting thread always sees
    only the sliding window, without copying an unbounded history.
    """

    def __init__(
        self,
        socket_path: str | None = None,
        *,
        window: int = DEFAULT_WINDOW,
        connect_timeout: float = 5.0,
    ) -> None:
        self._socket_path = socket_path
        self._connect_timeout = connect_timeout
        self._samples: deque[Sample] = deque(maxlen=window)
        self._lock = threading.Lock()
        self._stop = threading.Event()
        self._thread = threading.Thread(
            target=self._run,
            name="spatial-field-stream",
            daemon=True,
        )
        self._stream: object | None = None
        self._connected = False
        self._error: str | None = None

    @property
    def error(self) -> str | None:
        with self._lock:
            return self._error

    @property
    def running(self) -> bool:
        return self._thread.is_alive()

    @property
    def connected(self) -> bool:
        with self._lock:
            return self._connected

    def snapshot(self) -> list[Sample]:
        """Return a consistent copy of the current window."""

        with self._lock:
            return list(self._samples)

    def start(self) -> None:
        if self._thread.is_alive():
            raise RuntimeError("field stream is already running")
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
                client.wait_ready(timeout=self._connect_timeout)
                if self._stop.is_set():
                    return

                stream = client.rotation_magnetic_field(timeout=None)
                with self._lock:
                    self._stream = stream
                    self._connected = True
                if self._stop.is_set():
                    stream.cancel()
                    return

                for measurement in stream:
                    if self._stop.is_set():
                        break
                    sample = Sample(
                        time.monotonic(),
                        (measurement.tle_x, measurement.tle_y, measurement.tle_z),
                        (measurement.mlx_x, measurement.mlx_y, measurement.mlx_z),
                    )
                    with self._lock:
                        self._samples.append(sample)

                if not self._stop.is_set():
                    self._set_error("daemon closed the magnetic-field stream")
        except grpc.FutureTimeoutError:
            if not self._stop.is_set():
                self._set_error(
                    f"daemon is not reachable at {self._socket_path or 'default socket'}"
                )
        except grpc.RpcError as exc:
            if not self._stop.is_set():
                code = exc.code().name if exc.code() else "UNKNOWN"
                self._set_error(f"daemon stream failed ({code}): {exc.details()}")
        except Exception as exc:  # noqa: BLE001 - surfaced to the plot window
            if not self._stop.is_set():
                self._set_error(f"field stream failed: {exc}")
        finally:
            with self._lock:
                self._connected = False
                self._stream = None


def _positive_int(value: str) -> int:
    try:
        number = int(value)
    except ValueError as exc:
        raise argparse.ArgumentTypeError("must be an integer") from exc
    if number < 2:
        raise argparse.ArgumentTypeError("must be at least 2")
    return number


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="plot_field", description=__doc__)
    parser.add_argument(
        "--socket",
        default=None,
        help=(
            "daemon abstract socket name "
            f"(default: ${SOCKET_ENV_VAR} or {DEFAULT_SOCKET_PATH})"
        ),
    )
    parser.add_argument(
        "--window",
        type=_positive_int,
        default=DEFAULT_WINDOW,
        metavar="N",
        help=(
            "number of samples kept in the sliding window "
            f"(default: {DEFAULT_WINDOW})"
        ),
    )
    return parser


def _plot(stream: FieldStream) -> int:
    import matplotlib.pyplot as plt

    fig, axes = plt.subplots(2, 1, sharex=True, figsize=(10, 6))
    fig.suptitle("Spatial magnetic field (Bt = hypot(Bx, By), Bn = Bz, B = |B|)")

    lines: list[tuple[object, object, object]] = []
    for ax, label in zip(axes, ("TLE493D", "MLX90393")):
        line_bt, = ax.plot([], [], color="tab:blue", label="Bt")
        line_bn, = ax.plot([], [], color="tab:orange", label="Bn")
        line_b, = ax.plot([], [], color="tab:green", label="B")
        ax.set_ylabel(f"{label} field (mT)")
        ax.grid(True, linestyle="--", alpha=0.6)
        ax.legend(loc="upper right", ncol=3)
        lines.append((line_bt, line_bn, line_b))

    axes[-1].set_xlabel("time relative to newest sample (s)")

    try:
        while plt.fignum_exists(fig.number):
            samples = stream.snapshot()
            if samples:
                latest = samples[-1].time
                times = [sample.time - latest for sample in samples]
                left = times[0] if len(times) > 1 and times[0] < 0.0 else -1.0

                for sensor, (line_bt, line_bn, line_b) in zip(
                    ("tle", "mlx"), lines
                ):
                    values = [
                        decompose(getattr(sample, sensor)) for sample in samples
                    ]
                    line_bt.set_data(times, [value[0] for value in values])
                    line_bn.set_data(times, [value[1] for value in values])
                    line_b.set_data(times, [value[2] for value in values])

                for ax in axes:
                    ax.set_xlim(left, 0.0)
                    ax.relim()
                    ax.autoscale_view(scalex=False, scaley=True)

                fig.canvas.draw_idle()

            if stream.error is not None and not stream.running:
                print(stream.error, file=sys.stderr)
                return 1

            plt.pause(REFRESH_SECONDS)
    except KeyboardInterrupt:
        return 0
    finally:
        stream.stop()
        plt.close(fig)

    return 0


def main(argv: list[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)
    socket_path = args.socket or os.environ.get(SOCKET_ENV_VAR, DEFAULT_SOCKET_PATH)

    stream = FieldStream(socket_path, window=args.window)
    try:
        stream.start()
    except Exception as exc:  # noqa: BLE001 - reported to the user
        print(f"cannot start the field stream: {exc}", file=sys.stderr)
        return 1

    try:
        return _plot(stream)
    finally:
        stream.stop()


if __name__ == "__main__":
    raise SystemExit(main())
