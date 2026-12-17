#!/usr/bin/env python3
"""Request an orientation-module hard-iron calibration from the daemon.

The daemon forwards the request to the device, waits for the calibration to
finish and reports the outcome. Calibration takes about two seconds, so remove
the ball and keep the device still before starting it.

Usage::

    uv run python scripts/calibrate.py
    uv run python scripts/calibrate.py --socket spatial-daemon
    uv run python scripts/calibrate.py --timeout 20
"""

from __future__ import annotations

import argparse
import os
import sys

import grpc

from spatial_blender import SpatialClient
from spatial_blender.client import DEFAULT_SOCKET_PATH, SOCKET_ENV_VAR
from spatial_blender.proto import daemon_pb2


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="calibrate", description=__doc__)
    parser.add_argument(
        "--socket",
        default=None,
        help=(
            "daemon abstract socket name "
            f"(default: ${SOCKET_ENV_VAR} or {DEFAULT_SOCKET_PATH})"
        ),
    )
    parser.add_argument(
        "--timeout",
        type=float,
        default=20.0,
        metavar="SECONDS",
        help="how long to wait for the device to finish (default: 20)",
    )
    return parser


def _enum_name(enum_type: type, value: int) -> str:
    try:
        return enum_type.Name(value)
    except ValueError:
        return f"UNKNOWN({value})"


def main(argv: list[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)
    socket_path = args.socket or os.environ.get(SOCKET_ENV_VAR, DEFAULT_SOCKET_PATH)

    print(
        "requesting orientation calibration: "
        "remove the ball and keep the device still",
        flush=True,
    )

    try:
        with SpatialClient(socket_path) as client:
            client.wait_ready()
            result = client.calibrate_orientation_module(timeout=args.timeout)
    except grpc.FutureTimeoutError:
        print(f"daemon is not reachable at {socket_path}", file=sys.stderr)
        return 1
    except grpc.RpcError as exc:
        print(
            f"calibration request failed: {exc.code().name}: {exc.details()}",
            file=sys.stderr,
        )
        return 1

    module = _enum_name(daemon_pb2.ModuleId, result.module)
    status = _enum_name(daemon_pb2.CalibrationStatus, result.status)
    print(f"calibration finished: module={module} status={status}")

    if result.status == daemon_pb2.CALIBRATION_STATUS_SUCCESS:
        return 0
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
