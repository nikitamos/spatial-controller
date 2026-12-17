"""Integration tests for the Python client against the mock daemon."""

from __future__ import annotations

import itertools
import math

import grpc
import pytest

from spatial_blender import SpatialClient
from spatial_blender.client import socket_target
from spatial_blender.proto import daemon_pb2


def test_socket_target_uses_abstract_namespace() -> None:
    assert socket_target("spatial-daemon") == "unix-abstract:spatial-daemon"
    assert socket_target("unix-abstract:other") == "unix-abstract:other"
    assert socket_target("http://localhost:5000") == "http://localhost:5000"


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
    assert all(rotation.HasField("quat") for rotation in rotations)
    for rotation in rotations:
        q = rotation.quat
        norm = math.sqrt(q.x**2 + q.y**2 + q.z**2 + q.w**2)
        assert abs(norm - 1.0) < 1e-6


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


def test_calibrate_orientation_module(mock_socket: str) -> None:
    with SpatialClient(mock_socket) as client:
        client.wait_ready()
        result = client.calibrate_orientation_module()

    assert result.module == daemon_pb2.MODULE_ID_ROTATION
    assert result.status == daemon_pb2.CALIBRATION_STATUS_SUCCESS


def test_upload_download_calibration_profile(mock_socket: str) -> None:
    profile = daemon_pb2.CalibrationProfile(
        tle_x=1.0,
        tle_y=-2.0,
        tle_z=3.0,
        mlx_x=-4.0,
        mlx_y=5.0,
        mlx_z=-6.0,
    )
    with SpatialClient(mock_socket) as client:
        client.wait_ready()
        client.upload_calibration_profile(profile)
        downloaded = client.download_calibration_profile()

    assert downloaded == profile


def test_reset_device(mock_socket: str) -> None:
    with SpatialClient(mock_socket) as client:
        client.wait_ready()
        client.reset_device()


def test_calibrate_shift_module_is_stub(mock_socket: str) -> None:
    with SpatialClient(mock_socket) as client:
        client.wait_ready()
        with pytest.raises(grpc.RpcError) as exc_info:
            client.calibrate_shift_module()
    assert exc_info.value.code() == grpc.StatusCode.UNIMPLEMENTED
