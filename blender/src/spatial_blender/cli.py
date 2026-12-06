"""Command line interface for the Spatial controller client."""

from __future__ import annotations

import argparse
import sys
from collections.abc import Iterable, Iterator
from typing import Any

from .client import DEFAULT_SOCKET_PATH, SOCKET_ENV_VAR, SpatialClient, default_socket_path
from .proto import daemon_pb2

SEVERITY_NAMES = {
    "trace": daemon_pb2.LOG_SEVERITY_TRACE,
    "debug": daemon_pb2.LOG_SEVERITY_DEBUG,
    "info": daemon_pb2.LOG_SEVERITY_INFO,
    "warning": daemon_pb2.LOG_SEVERITY_WARNING,
    "error": daemon_pb2.LOG_SEVERITY_ERROR,
}


def _take(stream: Iterable[Any], count: int) -> Iterator[Any]:
    iterator = iter(stream)
    try:
        for _ in range(count):
            yield next(iterator)
    finally:
        cancel = getattr(stream, "cancel", None)
        if cancel is not None:
            cancel()


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="spatial-blender", description=__doc__)
    parser.add_argument(
        "--socket",
        default=None,
        help=f"daemon Unix socket path (default: ${SOCKET_ENV_VAR} or {DEFAULT_SOCKET_PATH})",
    )
    parser.add_argument(
        "--count",
        type=int,
        default=5,
        help="number of streamed messages to print (default: 5)",
    )
    subparsers = parser.add_subparsers(dest="command", required=True)

    subparsers.add_parser("last-log", help="fetch the most recent log entry")

    watch = subparsers.add_parser("watch-logs", help="stream log entries")
    watch.add_argument(
        "--min-severity",
        choices=tuple(SEVERITY_NAMES),
        default="trace",
        help="minimum severity to print (default: trace)",
    )

    subparsers.add_parser("rotations", help="stream raw rotation reports")
    subparsers.add_parser("positions", help="stream raw position reports")
    return parser


def main(argv: list[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)

    with SpatialClient(args.socket or default_socket_path()) as client:
        client.wait_ready()

        if args.command == "last-log":
            print(client.last_log())
            return 0

        if args.command == "watch-logs":
            stream = client.watch_logs(SEVERITY_NAMES[args.min_severity])
            for entry in _take(stream, args.count):
                print(f"[{daemon_pb2.LogSeverity.Name(entry.severity)}] {entry.content}")
            return 0

        if args.command == "rotations":
            for rotation in _take(client.raw_rotations(), args.count):
                print(rotation)
            return 0

        if args.command == "positions":
            for position in _take(client.raw_positions(), args.count):
                print(position)
            return 0

    print(f"unknown command: {args.command}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
