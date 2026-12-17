"""Integration test for the calibration request script."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

BLENDER_DIR = Path(__file__).resolve().parents[1]
SCRIPT = BLENDER_DIR / "scripts" / "calibrate.py"


def test_calibrate_script_requests_calibration(mock_socket: str) -> None:
    result = subprocess.run(
        [sys.executable, str(SCRIPT), "--socket", mock_socket],
        cwd=BLENDER_DIR,
        capture_output=True,
        text=True,
        timeout=30,
    )

    assert result.returncode == 0, result.stderr
    assert "CALIBRATION_STATUS_SUCCESS" in result.stdout
