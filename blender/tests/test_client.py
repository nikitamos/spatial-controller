"""Integration tests for the Python client against the mock daemon."""

from __future__ import annotations

import itertools

from spatial_blender import SpatialClient, socket_target
from spatial_blender.proto import daemon_pb2


def test_socket_target_is_unix_uri() -> None:
    assert socket_target("/tmp/example.sock") == "unix:///tmp/example.sock"
    assert socket_target("unix:///tmp/example.sock") == "unix:///tmp/example.sock"


def test_last_log(mock_socket: str) -> None:
    with SpatialClient(mock_socket) as client:
        client.wait_ready()
        entry = client.last_log()

    assert entry.content
    assert entry.origin == "mock-daemon"
    assert entry.severity == daemon_pb2.LOG_SEVERITY_INFO


def test_watch_logs_filters_by_severity(mock_socket: str) -> None:
    with SpatialClient(mock_socket) as client:
        client.wait_ready()
        stream = client.watch_logs(daemon_pb2.LOG_SEVERITY_WARNING)
        try:
            entries = list(itertools.islice(stream, 3))
        finally:
            stream.cancel()

    assert len(entries) == 3
    assert all(entry.severity >= daemon_pb2.LOG_SEVERITY_WARNING for entry in entries)


def test_raw_rotations(mock_socket: str) -> None:
    with SpatialClient(mock_socket) as client:
        client.wait_ready()
        stream = client.raw_rotations()
        try:
            rotations = list(itertools.islice(stream, 3))
        finally:
            stream.cancel()

    assert len(rotations) == 3
    assert all(rotation.raw_y == rotation.raw_x * 2 for rotation in rotations)


def test_raw_positions(mock_socket: str) -> None:
    with SpatialClient(mock_socket) as client:
        client.wait_ready()
        stream = client.raw_positions()
        try:
            positions = list(itertools.islice(stream, 3))
        finally:
            stream.cancel()

    assert len(positions) == 3
    assert all(position.raw_z == position.raw_x * 3 for position in positions)
