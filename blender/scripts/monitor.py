#!/usr/bin/env python3
"""Show the raw magnetometer readings on a single, self-updating console line.

Streams ``RotationMagneticField`` from the daemon and rewrites the same terminal
line for every new sample, so the screen always shows only the latest reading.
Both sensors sit in fixed-width columns with three decimal places, which keeps
the decimal points and the signs from jittering as the field changes.

The values are the raw fields as the daemon sends them: millitesla, already
hard-iron compensated by the firmware, not pose-recovered or filtered.

Usage::

    uv run python scripts/monitor.py
    uv run python scripts/monitor.py --socket spatial-daemon
    uv run python scripts/monitor.py --interval 0.1 --count 20

When the output is not a terminal (a pipe or a file) the line is never cleared;
every sample is written on its own line instead.
"""

from __future__ import annotations

import argparse
import os
import sys
import time

import grpc

from spatial_blender import SpatialClient
from spatial_blender.client import DEFAULT_SOCKET_PATH, SOCKET_ENV_VAR
from spatial_blender.proto import daemon_pb2

#: Erase the whole line and return the cursor to its start.
CLEAR_LINE = "\x1b[2K\r"

#: Decimal places for every field component and magnitude.
DECIMALS = 3

#: Width of one signed component column. "+0.123" occupies seven characters,
#: so a seven-wide column aligns the decimal points for fields below 10 mT.
COMPONENT_WIDTH = 7


def _norm(vector: tuple[float, float, float]) -> float:
    return (vector[0] ** 2 + vector[1] ** 2 + vector[2] ** 2) ** 0.5


def _components(vector: tuple[float, float, float]) -> str:
    return " ".join(f"{value:+{COMPONENT_WIDTH}.{DECIMALS}f}" for value in vector)


def format_sample(measurement: daemon_pb2.RotationMeasurement) -> str:
    """One aligned line for a streamed measurement."""

    tle = (measurement.tle_x, measurement.tle_y, measurement.tle_z)
    mlx = (measurement.mlx_x, measurement.mlx_y, measurement.mlx_z)
    tle_norm = _norm(tle)
    mlx_norm = _norm(mlx)
    return (
        f"TLE {_components(tle)} ({tle_norm:.{DECIMALS}f})  "
        f"MLX {_components(mlx)} ({mlx_norm:.{DECIMALS}f}) mT"
    )


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="monitor", description=__doc__)
    parser.add_argument(
        "--socket",
        default=None,
        help=(
            "daemon abstract socket name "
            f"(default: ${SOCKET_ENV_VAR} or {DEFAULT_SOCKET_PATH})"
        ),
    )
    parser.add_argument(
        "--interval",
        type=float,
        default=0.0,
        metavar="SECONDS",
        help="minimum time between redraws (default: redraw every sample)",
    )
    parser.add_argument(
        "--count",
        type=int,
        default=0,
        metavar="N",
        help="stop after N redraws (default: run until interrupted)",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)
    socket_path = args.socket or os.environ.get(SOCKET_ENV_VAR, DEFAULT_SOCKET_PATH)
    interactive = sys.stdout.isatty()

    try:
        with SpatialClient(socket_path) as client:
            client.wait_ready()
            stream = client.rotation_magnetic_field()
            previous: str | None = None
            drawn = 0.0
            count = 0
            try:
                for measurement in stream:
                    now = time.monotonic()
                    if args.interval and now - drawn < args.interval:
                        continue
                    line = format_sample(measurement)
                    if line == previous:
                        continue

                    if interactive:
                        sys.stdout.write(CLEAR_LINE + line)
                    else:
                        sys.stdout.write(line + "\n")
                    sys.stdout.flush()

                    previous = line
                    drawn = now
                    count += 1
                    if args.count and count >= args.count:
                        break
            except KeyboardInterrupt:
                pass
            finally:
                cancel = getattr(stream, "cancel", None)
                if cancel is not None:
                    cancel()
    except grpc.FutureTimeoutError:
        print(f"daemon is not reachable at {socket_path}", file=sys.stderr)
        return 1
    except grpc.RpcError as exc:
        print(f"daemon stream failed: {exc.details()}", file=sys.stderr)
        return 1
    finally:
        if interactive:
            # Leave the shell prompt on its own line.
            sys.stdout.write("\n")
            sys.stdout.flush()

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
