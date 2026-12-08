"""Shared pytest fixtures for the Spatial client integration tests."""

from __future__ import annotations

import subprocess
import uuid
from collections.abc import Iterator
from pathlib import Path

import grpc
import pytest

REPO_DIR = Path(__file__).resolve().parents[2]
MOCK_BINARY = REPO_DIR / "target" / "debug" / "mock_daemon"


@pytest.fixture(scope="session")
def mock_socket() -> Iterator[str]:
    """Build and run the Rust mock daemon, yielding its abstract socket name."""

    subprocess.run(
        ["cargo", "build", "--quiet", "-p", "client", "--bin", "mock_daemon"],
        cwd=REPO_DIR,
        check=True,
    )

    # Abstract sockets are not visible on the filesystem, so pick a unique name
    # instead of relying on a temporary path. This also keeps the Python and UI
    # test suites from colliding when they run in parallel.
    socket_name = f"spatial-test-{uuid.uuid4().hex}"
    process = subprocess.Popen(
        [str(MOCK_BINARY), socket_name],
        cwd=REPO_DIR,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )

    channel = grpc.insecure_channel(f"unix-abstract:{socket_name}")
    try:
        grpc.channel_ready_future(channel).result(timeout=15)
    except Exception:
        process.terminate()
        process.wait(timeout=5)
        raise
    finally:
        channel.close()

    try:
        yield socket_name
    finally:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)
