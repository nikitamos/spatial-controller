"""Shared pytest fixtures for the Spatial client integration tests."""

from __future__ import annotations

import subprocess
from collections.abc import Iterator
from pathlib import Path

import grpc
import pytest

REPO_DIR = Path(__file__).resolve().parents[2]
MOCK_BINARY = REPO_DIR / "target" / "debug" / "mock_daemon"


@pytest.fixture(scope="session")
def mock_socket(tmp_path_factory: pytest.TempPathFactory) -> Iterator[str]:
    """Build and run the Rust mock daemon, yielding its Unix socket path."""

    subprocess.run(
        ["cargo", "build", "--quiet", "-p", "client", "--bin", "mock_daemon"],
        cwd=REPO_DIR,
        check=True,
    )

    socket_path = tmp_path_factory.mktemp("daemon") / "daemon.sock"
    process = subprocess.Popen(
        [str(MOCK_BINARY), str(socket_path)],
        cwd=REPO_DIR,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )

    channel = grpc.insecure_channel(f"unix://{socket_path}")
    try:
        grpc.channel_ready_future(channel).result(timeout=15)
    except Exception:
        process.terminate()
        process.wait(timeout=5)
        raise
    finally:
        channel.close()

    try:
        yield str(socket_path)
    finally:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)
