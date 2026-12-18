"""Tests for the daemon-backed position/shift stream."""

from __future__ import annotations

import time
import uuid

import pytest

from spatial_blender.position import (
    PositionAccumulator,
    PositionStream,
    normalize_axis,
    position_offset,
)


def test_accumulator_takes_latest_and_normalizes() -> None:
    accumulator = PositionAccumulator()
    accumulator.add(32767.0, -32767.0, 0.0)
    accumulator.add(16384.0, 0.0, -8192.0)

    x, y, z = accumulator.take()
    assert x == pytest.approx(16384 / 32767.0)
    assert y == pytest.approx(0.0)
    assert z == pytest.approx(-8192 / 32767.0)
    assert accumulator.take() is None


def test_accumulator_accepts_raw_position_and_clamps() -> None:
    from spatial_blender.proto import daemon_pb2

    accumulator = PositionAccumulator()
    accumulator.add_position(
        daemon_pb2.RawPosition(raw_x=100000, raw_y=-100000, raw_z=32767)
    )

    assert accumulator.take() == (1.0, -1.0, 1.0)
    assert normalize_axis(0) == 0.0


def test_position_offset_matches_reference_position_script() -> None:
    # Raw fields = the full i16 range map to +/-10 mm, scaled by 30; Z is
    # inverted for Blender.
    position = (1.0, -0.5, 1.0)
    offset = position_offset(position, full_scale=0.010, sensitivity=30.0)
    assert offset == pytest.approx((0.3, -0.15, -0.3))

    upright = position_offset(
        position, full_scale=0.010, sensitivity=30.0, invert_z=False
    )
    assert upright == pytest.approx((0.3, -0.15, 0.3))


def _wait_for(predicate, timeout: float = 5.0) -> bool:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(0.01)
    return predicate()


def test_position_stream_receives_samples(mock_socket: str) -> None:
    accumulator = PositionAccumulator()
    stream = PositionStream(mock_socket, accumulator=accumulator)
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

    sample = accumulator.take()
    assert sample is not None
    x, y, z = sample
    # Mock positions grow as step, 2*step, 3*step.
    assert x > 0
    assert y == pytest.approx(2 * x)
    assert z == pytest.approx(3 * x)


def test_position_stream_reports_missing_daemon() -> None:
    socket_name = f"spatial-missing-{uuid.uuid4().hex}"
    stream = PositionStream(socket_name, connect_timeout=0.2)
    stream.start()
    try:
        assert _wait_for(lambda: stream.error is not None, timeout=5.0)
        assert stream.error is not None
        assert "daemon" in stream.error.lower()
    finally:
        stream.stop()


def test_stop_is_idempotent(mock_socket: str) -> None:
    stream = PositionStream(mock_socket)
    stream.start()
    assert _wait_for(lambda: stream.samples >= 1 or stream.error is not None)
    stream.stop()
    stream.stop()

    assert stream.error is None
