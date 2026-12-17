"""Tests for the daemon-backed rotation stream."""

from __future__ import annotations

import time
import uuid

import pytest

from spatial_blender.rotation import RotationAccumulator, RotationStream


def test_accumulator_take_resets() -> None:
    accumulator = RotationAccumulator()
    accumulator.add(1.0, 2.0, 3.0)
    accumulator.add(4.0, 5.0, 6.0)

    assert accumulator.take() == (5.0, 7.0, 9.0)
    assert accumulator.take() == (0.0, 0.0, 0.0)


def test_accumulator_accepts_raw_rotation() -> None:
    from spatial_blender.proto import daemon_pb2

    accumulator = RotationAccumulator()
    accumulator.add_rotation(daemon_pb2.RawRotation(raw_x=-2, raw_y=5, raw_z=0))

    assert accumulator.take() == (-2.0, 5.0, 0.0)


def _wait_for(predicate, timeout: float = 5.0) -> bool:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(0.01)
    return predicate()


def test_rotation_stream_receives_samples(mock_socket: str) -> None:
    accumulator = RotationAccumulator()
    stream = RotationStream(mock_socket, accumulator=accumulator)
    stream.start()
    try:
        assert _wait_for(lambda: stream.samples >= 3 or stream.error is not None)
        assert stream.error is None
        assert stream.connected
        assert stream.samples >= 3
    finally:
        stream.stop()

    assert stream.error is None
    assert not stream.connected

    dx, dy, dz = accumulator.take()
    # The mock sends a zero delta first, then +1 degree around Z per message.
    assert dx == pytest.approx(0)
    assert dz == pytest.approx(0)
    assert dy == pytest.approx(stream.samples - 1)


def test_rotation_stream_reports_missing_daemon() -> None:
    socket_name = f"spatial-missing-{uuid.uuid4().hex}"
    stream = RotationStream(socket_name, connect_timeout=0.2)
    stream.start()
    try:
        assert _wait_for(lambda: stream.error is not None, timeout=5.0)
        assert stream.error is not None
        assert "daemon" in stream.error.lower()
    finally:
        stream.stop()


def test_stop_is_idempotent(mock_socket: str) -> None:
    stream = RotationStream(mock_socket)
    stream.start()
    assert _wait_for(lambda: stream.samples >= 1 or stream.error is not None)
    stream.stop()
    stream.stop()

    assert stream.error is None
