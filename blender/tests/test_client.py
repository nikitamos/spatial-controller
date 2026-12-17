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
    # The mock sends a zero delta first, then one degree around Z per sample.
    assert all(
        rotation.raw_x == 0 and rotation.raw_z == 0 for rotation in rotations
    )
    assert rotations[0].raw_y == 0
    assert all(rotation.raw_y == 1 for rotation in rotations[1:])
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
        shift_d1=2048.0,
        shift_d2=2047.0,
        shift_d3=2046.0,
        shift_d4=2045.0,
        shift_d5=2044.0,
        shift_valid=True,
    )
    with SpatialClient(mock_socket) as client:
        client.wait_ready()
        client.upload_calibration_profile(profile)
        downloaded = client.download_calibration_profile()

    assert downloaded == profile


def test_watch_position_health(mock_socket: str) -> None:
    with SpatialClient(mock_socket) as client:
        client.wait_ready()
        stream = client.watch_position_health()
        try:
            health = next(iter(stream))
        finally:
            stream.cancel()

    assert health.state == daemon_pb2.POSITION_SYSTEM_STATE_RUNNING
    assert health.fault_mask == 0
    assert health.suspect_mask == 0
    assert health.saturated_mask == 0
    assert health.sustained_saturation_mask == 0
    assert health.verified


def test_reset_device(mock_socket: str) -> None:
    with SpatialClient(mock_socket) as client:
        client.wait_ready()
        client.reset_device()


def test_calibrate_shift_module(mock_socket: str) -> None:
    with SpatialClient(mock_socket) as client:
        client.wait_ready()
        result = client.calibrate_shift_module()
        profile = client.download_calibration_profile()

    assert result.module == daemon_pb2.MODULE_ID_POSITION
    assert result.status == daemon_pb2.CALIBRATION_STATUS_SUCCESS
    assert profile.shift_valid
    assert profile.shift_d1 == 2048.0


def test_client_honors_socket_env(monkeypatch: pytest.MonkeyPatch) -> None:
    captured: dict[str, str] = {}

    class FakeChannel:
        def close(self) -> None:
            pass

        def __getattr__(self, name: str):
            return lambda *args, **kwargs: None

    def fake_channel(target: str, options: object = None) -> FakeChannel:
        captured["target"] = target
        return FakeChannel()

    monkeypatch.setenv("SPATIAL_DAEMON_SOCKET", "from-env")
    monkeypatch.setattr(grpc, "insecure_channel", fake_channel)
    with SpatialClient():
        pass

    assert captured["target"] == "unix-abstract:from-env"
