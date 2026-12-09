"""Hard-iron calibration helper for the Spatial controller.

Streams ``RotationMeasurement`` messages from the daemon and averages both
magnetometers while the device is held still with no magnet nearby. Whatever
the sensors read then is a constant bias — their own offset, PCB bias and
Earth's field — so the average is the hard-iron offset to subtract later.

If the firmware already subtracts ``MLX_HARD_IRON_OFFSET_MT`` from the streamed
value, pass that constant with ``--mlx-offset`` so the printed MLX bias is the
full offset rather than the residual.

Usage::

    spatial-blender --seconds 5
    spatial-blender --seconds 5 --mlx-offset 0.18 0.55 0.98
"""

from __future__ import annotations

import argparse
import os
import sys
import time
from collections.abc import Sequence

import grpc
from google.protobuf import empty_pb2

from .client import DEFAULT_SOCKET_PATH, SOCKET_ENV_VAR, socket_target
from .proto import daemon_pb2_grpc

Vector = tuple[float, float, float]

ZERO: Vector = (0.0, 0.0, 0.0)

#: Warn above this per-axis standard deviation, in millitesla.
NOISY_MT = 0.1


def _add(a: Vector, b: Vector) -> Vector:
    return (a[0] + b[0], a[1] + b[1], a[2] + b[2])


def _mean_std(samples: Sequence[Vector]) -> tuple[Vector, Vector]:
    n = len(samples)
    mean: Vector = (
        sum(s[0] for s in samples) / n,
        sum(s[1] for s in samples) / n,
        sum(s[2] for s in samples) / n,
    )
    std: Vector = (
        (sum((s[0] - mean[0]) ** 2 for s in samples) / n) ** 0.5,
        (sum((s[1] - mean[1]) ** 2 for s in samples) / n) ** 0.5,
        (sum((s[2] - mean[2]) ** 2 for s in samples) / n) ** 0.5,
    )
    return mean, std


def _norm(v: Vector) -> float:
    return (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]) ** 0.5


def _fmt(v: Vector) -> str:
    return f"({v[0]:+.6f}, {v[1]:+.6f}, {v[2]:+.6f})"


def _collect(
    stub: daemon_pb2_grpc.SpatialControllerDaemonStub,
    seconds: float,
    settle: float,
) -> tuple[list[Vector], list[Vector]]:
    """Accumulate one sample per streamed measurement for ``seconds``."""

    tle: list[Vector] = []
    mlx: list[Vector] = []
    deadline = settle + seconds

    started = time.monotonic()
    # A call deadline guarantees the loop ends even if the device stops sending.
    stream = stub.RotationMagneticField(empty_pb2.Empty(), timeout=deadline + 1.0)
    try:
        for measurement in stream:
            elapsed = time.monotonic() - started
            if elapsed >= deadline:
                break
            if elapsed < settle:
                continue

            t = (measurement.tle_x, measurement.tle_y, measurement.tle_z)
            x = (measurement.mlx_x, measurement.mlx_y, measurement.mlx_z)
            if t == ZERO and x == ZERO:
                # The firmware pads failed MLX reads with zeros; skip those.
                continue

            tle.append(t)
            mlx.append(x)
    except grpc.RpcError as exc:
        if exc.code() != grpc.StatusCode.DEADLINE_EXCEEDED:
            raise
    finally:
        stream.cancel()

    return tle, mlx


def _report(name: str, samples: Sequence[Vector], offset: Vector = ZERO) -> Vector | None:
    if not samples:
        print(f"{name}: no samples")
        return None

    mean, std = _mean_std(samples)
    print(
        f"{name}: n={len(samples)}  "
        f"mean={_fmt(mean)} mT  "
        f"|b|={_norm(mean):.6f} mT  "
        f"std=({std[0]:.6f}, {std[1]:.6f}, {std[2]:.6f}) mT"
    )
    if max(std) > NOISY_MT:
        print(f"  warning: {name} is noisy, keep the device still and rerun")

    if offset == ZERO:
        return mean

    bias = _add(mean, offset)
    print(f"  bias = mean + {_fmt(offset)} = {_fmt(bias)} mT  |b|={_norm(bias):.6f} mT")
    return bias


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="spatial-blender", description=__doc__)
    parser.add_argument(
        "--socket",
        default=os.environ.get(SOCKET_ENV_VAR, DEFAULT_SOCKET_PATH),
        help=f"daemon Unix socket name (default: ${SOCKET_ENV_VAR} or {DEFAULT_SOCKET_PATH})",
    )
    parser.add_argument(
        "--seconds",
        type=float,
        default=5.0,
        help="sampling duration in seconds (default: 5)",
    )
    parser.add_argument(
        "--settle",
        type=float,
        default=1.0,
        help="seconds to discard before sampling (default: 1)",
    )
    parser.add_argument(
        "--mlx-offset",
        nargs=3,
        type=float,
        default=ZERO,
        metavar=("X", "Y", "Z"),
        help=(
            "MLX_HARD_IRON_OFFSET_MT currently compiled into the firmware; "
            "added back to the streamed value (default: 0 0 0)"
        ),
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)
    mlx_offset: Vector = (
        args.mlx_offset[0],
        args.mlx_offset[1],
        args.mlx_offset[2],
    )

    channel = grpc.insecure_channel(
        socket_target(args.socket),
        options=(("grpc.default_authority", "localhost"),),
    )
    try:
        grpc.channel_ready_future(channel).result(timeout=5.0)
    except grpc.FutureTimeoutError:
        print(f"daemon is not reachable at {args.socket}", file=sys.stderr)
        channel.close()
        return 1

    print(
        f"sampling for {args.seconds:g} s "
        f"(discarding {args.settle:g} s): remove the ball and keep the device still",
        flush=True,
    )

    stub = daemon_pb2_grpc.SpatialControllerDaemonStub(channel)
    try:
        tle, mlx = _collect(stub, args.seconds, args.settle)
    except KeyboardInterrupt:
        print("\ninterrupted", file=sys.stderr)
        return 130
    except grpc.RpcError as exc:
        print(f"daemon stream failed: {exc.details()}", file=sys.stderr)
        return 1
    finally:
        channel.close()

    if not tle and not mlx:
        print("no measurements received, check the device connection", file=sys.stderr)
        return 1

    tle_bias = _report("TLE493D", tle)
    mlx_bias = _report("MLX90393", mlx, mlx_offset)

    print()
    print("hard-iron offsets in device/spatial/src/orientation/mod.rs:")
    if tle_bias is not None:
        print(
            "pub const TLE_HARD_IRON_OFFSET_MT: Vec3 = "
            f"Vec3::new({tle_bias[0]:.6f}, {tle_bias[1]:.6f}, {tle_bias[2]:.6f});"
        )
    if mlx_bias is not None:
        print(
            "pub const MLX_HARD_IRON_OFFSET_MT: Vec3 = "
            f"Vec3::new({mlx_bias[0]:.6f}, {mlx_bias[1]:.6f}, {mlx_bias[2]:.6f});"
        )
        if mlx_offset == ZERO:
            print(
                "note: if the firmware subtracts a non-zero MLX_HARD_IRON_OFFSET_MT, "
                "pass it with --mlx-offset"
            )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
