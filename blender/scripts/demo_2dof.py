#!/usr/bin/env python3
"""Simple 2DoF orientation demo: cube follows the ball.

Loads a field map recorded by ``field_map.py``, connects to the daemon,
reads the live magnetic field, and looks up the nearest pose in the map.
The recovered (yaw, pitch) drives a matplotlib 3D cube.

2DoF only: roll is fixed to 0. A 3DoF demo (with roll recovery) comes
later, after dipoles or a roll-aware map.

Usage::

    uv run python scripts/demo_2dof.py
    uv run python scripts/demo_2dof.py field_map.json --sensors mlx
"""

from __future__ import annotations

import argparse
import math
import os
import sys
import threading
import time
from pathlib import Path

import numpy as np

from spatial_blender import SpatialClient
from spatial_blender.client import DEFAULT_SOCKET_PATH, SOCKET_ENV_VAR

_THIS_DIR = Path(__file__).resolve().parent
if str(_THIS_DIR) not in sys.path:
    sys.path.insert(0, str(_THIS_DIR))

from field_map import (  # noqa: E402
    DEFAULT_FILE,
    _field_from_measurement,
    _pose_means,
    _resolve_sensors,
    _sensor_noise,
    _valid,
    _weighted_distance,
    load_map,
)


def rotation_matrix(yaw_deg: float, pitch_deg: float, roll_deg: float) -> np.ndarray:
    """R = Rz(yaw) @ Ry(pitch) @ Rx(roll), degrees, ball -> lab."""
    cy, sy = math.cos(math.radians(yaw_deg)), math.sin(math.radians(yaw_deg))
    cp, sp = math.cos(math.radians(pitch_deg)), math.sin(math.radians(pitch_deg))
    cr, sr = math.cos(math.radians(roll_deg)), math.sin(math.radians(roll_deg))
    return np.array(
        [
            [cy * cp, cy * sp * sr - sy * cr, cy * sp * cr + sy * sr],
            [sy * cp, sy * sp * sr + cy * cr, sy * sp * cr - cy * sr],
            [-sp, cp * sr, cp * cr],
        ],
        dtype=float,
    )


def make_cube(size: float = 0.7):
    s = size
    vertices = np.array(
        [
            [-s, -s, -s], [s, -s, -s], [s, s, -s], [-s, s, -s],
            [-s, -s, s], [s, -s, s], [s, s, s], [-s, s, s],
        ],
        dtype=float,
    )
    faces = [
        [0, 1, 2, 3],  # -Z
        [4, 5, 6, 7],  # +Z
        [0, 1, 5, 4],  # -Y
        [2, 3, 7, 6],  # +Y
        [1, 2, 6, 5],  # +X
        [3, 0, 4, 7],  # -X
    ]
    return vertices, faces


class FieldReader:
    """Background thread keeping only the latest valid field sample."""

    def __init__(
        self,
        socket_path: str | None,
        sensors: tuple[str, ...],
        connect_timeout: float = 5.0,
    ) -> None:
        self._socket_path = socket_path
        self._sensors = sensors
        self._connect_timeout = connect_timeout
        self._lock = threading.Lock()
        self._stop = threading.Event()
        self._last_field: dict | None = None
        self._last_time: float | None = None
        self._error: str | None = None
        self._connected = False
        self._stream = None
        self._thread = threading.Thread(
            target=self._run, daemon=True, name="field-reader"
        )

    @property
    def error(self) -> str | None:
        with self._lock:
            return self._error

    @property
    def running(self) -> bool:
        return self._thread.is_alive()

    @property
    def connected(self) -> bool:
        with self._lock:
            return self._connected

    def latest(self):
        with self._lock:
            return self._last_field, self._last_time

    def start(self) -> None:
        self._thread.start()

    def stop(self, timeout: float = 0.5) -> None:
        self._stop.set()
        with self._lock:
            stream = self._stream
        if stream is not None:
            cancel = getattr(stream, "cancel", None)
            if cancel is not None:
                cancel()
        if self._thread.is_alive() and threading.current_thread() is not self._thread:
            self._thread.join(timeout)

    def _run(self) -> None:
        try:
            with SpatialClient(self._socket_path) as client:
                client.wait_ready(timeout=self._connect_timeout)
                if self._stop.is_set():
                    return
                stream = client.rotation_magnetic_field()
                with self._lock:
                    self._stream = stream
                    self._connected = True
                for m in stream:
                    if self._stop.is_set():
                        break
                    fields = _field_from_measurement(m)
                    if not all(_valid(fields[s]) for s in self._sensors):
                        continue
                    field = {s: fields[s] for s in self._sensors}
                    with self._lock:
                        self._last_field = field
                        self._last_time = time.monotonic()
        except Exception as exc:  # noqa: BLE001 — surfaced to the demo window
            if not self._stop.is_set():
                with self._lock:
                    self._error = str(exc)
        finally:
            with self._lock:
                self._connected = False
                self._stream = None


def angle_diff_deg(a: float, b: float) -> float:
    """Shortest signed difference a - b, degrees, in [-180, 180)."""
    return (a - b + 180.0) % 360.0 - 180.0


class NearestPose:
    """Pose means; supports top-K lookup by whitened field distance."""

    def __init__(self, poses, sensors, sigma):
        self.poses = poses
        self.sensors = sensors
        self.sigma = sigma
        self.means = [_pose_means(p) for p in poses]

    def top_k(self, field, k: int):
        scored = [
            (_weighted_distance(field, m, self.sensors, self.sigma), i)
            for i, m in enumerate(self.means)
        ]
        scored.sort()
        top = scored[:k]
        if not top:
            return []
        d0 = top[0][0]
        d1 = top[1][0] if len(top) > 1 else float("inf")
        ratio = d1 / d0 if d0 > 0 else float("inf")
        return [(self.poses[i], d, ratio) for d, i in top]


class Tracker:
    """Hysteresis selection + interpolation among close candidates + EMA.

    Three stages per sample:
      1. Hysteresis: among top-K by field, pick the pose minimizing
         field_dist + w * (|dyaw|/20 + |dpitch|/3).  This prevents
         flipping between ambiguous poses (yaw=20/280, etc).
      2. Interpolation: weighted average (weight 1/d) over candidates
         that are close to the winner in angle (<30 deg) and field
         (<3 * winner_dist).  Smooths the bin transitions.
      3. EMA: yaw = prev + smooth*(new - prev)  (same for pitch).
         Optional final smoothing.
    """

    def __init__(
        self,
        nn: NearestPose,
        hysteresis_weight: float = 10.0,
        top_k: int = 6,
        smooth: float = 0.7,
        interpolate: bool = True,
    ):
        self.nn = nn
        self.k = top_k
        self.w = hysteresis_weight
        self.smooth = smooth
        self.interpolate = interpolate
        self.prev_yaw: float | None = None
        self.prev_pitch: float | None = None

    def update(self, field):
        candidates = self.nn.top_k(field, self.k)
        if not candidates:
            return None

        # --- Stage 1: hysteresis selection ---
        if self.prev_yaw is None:
            winner_pose, winner_dist, winner_ratio = candidates[0]
        else:
            best = None
            for pose, d, r in candidates:
                dy = abs(angle_diff_deg(pose["yaw_deg"], self.prev_yaw))
                dp = abs(angle_diff_deg(pose["pitch_deg"], self.prev_pitch))
                score = d + self.w * (dy / 20.0 + dp / 3.0)
                if best is None or score < best[0]:
                    best = (score, pose, d, r)
            _, winner_pose, winner_dist, winner_ratio = best

        wy = winner_pose["yaw_deg"]
        wp = winner_pose["pitch_deg"]

        # --- Stage 2: interpolation ---
        if self.interpolate:
            close = [(winner_pose, winner_dist)]
            for p, d, _ in candidates:
                if p is winner_pose:
                    continue
                if (
                    abs(angle_diff_deg(p["yaw_deg"], wy)) < 30.0
                    and abs(angle_diff_deg(p["pitch_deg"], wp)) < 30.0
                    and d < winner_dist * 3.0
                ):
                    close.append((p, d))
            if len(close) >= 2:
                weights = [1.0 / (d + 1e-6) for _, d in close]
                total = sum(weights)
                yaw = wy + sum(
                    w * angle_diff_deg(p["yaw_deg"], wy)
                    for (p, _), w in zip(close, weights)
                ) / total
                pitch = wp + sum(
                    w * angle_diff_deg(p["pitch_deg"], wp)
                    for (p, _), w in zip(close, weights)
                ) / total
            else:
                yaw, pitch = wy, wp
        else:
            yaw, pitch = wy, wp

        # --- Stage 3: EMA smoothing ---
        if self.prev_yaw is not None and self.smooth < 1.0:
            yaw = self.prev_yaw + self.smooth * angle_diff_deg(yaw, self.prev_yaw)
            pitch = self.prev_pitch + self.smooth * angle_diff_deg(
                pitch, self.prev_pitch
            )

        self.prev_yaw = yaw
        self.prev_pitch = pitch
        return yaw, pitch, winner_dist, winner_ratio

def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("file", nargs="?", default=DEFAULT_FILE)
    parser.add_argument("--socket", default=None)
    parser.add_argument(
        "--sensors",
        default="auto",
        metavar="LIST",
        help="comma-separated sensors: tle, mlx, or auto (default)",
    )
    parser.add_argument("--fps", type=float, default=20.0)
    args = parser.parse_args(argv)

    socket_path = args.socket or os.environ.get(SOCKET_ENV_VAR, DEFAULT_SOCKET_PATH)

    data = load_map(Path(args.file))
    poses = data["poses"]
    poses = [p for p in poses if p.get("source") != "anchor"]
    sensors = _resolve_sensors(args.sensors, poses)
    sigma = _sensor_noise(poses, sensors)
    nn = NearestPose(poses, sensors, sigma)
    tracker = Tracker(
        nn,
        hysteresis_weight=10.0,
        top_k=6,
        smooth=0.7,
        interpolate=True,
    )
    print(f"loaded {len(poses)} poses, sensors: {', '.join(sensors)}")
    print(f"socket: {socket_path}")

    reader = FieldReader(socket_path, sensors)
    reader.start()

    import matplotlib.pyplot as plt
    from mpl_toolkits.mplot3d.art3d import Poly3DCollection

    fig = plt.figure(figsize=(8, 8))
    ax = fig.add_subplot(111, projection="3d")
    ax.set_xlim(-1.5, 1.5)
    ax.set_ylim(-1.5, 1.5)
    ax.set_zlim(-1.5, 1.5)
    ax.set_box_aspect([1, 1, 1])
    ax.view_init(elev=25, azim=-60)
    ax.set_xlabel("X lab")
    ax.set_ylabel("Y lab")
    ax.set_zlabel("Z lab")

    # World-frame reference axes
    ax.plot([-1.2, 1.2], [0, 0], [0, 0], "r-", alpha=0.35, lw=0.8)
    ax.plot([0, 0], [-1.2, 1.2], [0, 0], "g-", alpha=0.35, lw=0.8)
    ax.plot([0, 0], [0, 0], [-1.2, 1.2], "b-", alpha=0.35, lw=0.8)

    vertices, faces = make_cube(0.7)
    face_colors = ["#1f77b4", "#2ca02c", "#ff7f0e", "#d62728", "#9467bd", "#8c564b"]

    def cube_verts(rot: np.ndarray):
        rotated = (rot @ vertices.T).T
        return [rotated[f] for f in faces]

    poly = Poly3DCollection(
        cube_verts(np.eye(3)),
        facecolors=face_colors,
        edgecolors="k",
        linewidths=0.5,
        alpha=0.85,
    )
    ax.add_collection3d(poly)

    info = ax.text2D(
        0.02,
        0.98,
        "",
        transform=ax.transAxes,
        va="top",
        ha="left",
        family="monospace",
        fontsize=9,
    )
    fig.suptitle("Spatial 2DoF demo (yaw + pitch, roll=0)", fontsize=12)

    try:
        while plt.fignum_exists(fig.number):
            field, _ = reader.latest()
            lines: list[str] = []

            if field is not None:
                result = tracker.update(field)
                if result is not None:
                    yaw, pitch, dist, ratio = result
                    R = rotation_matrix(yaw, pitch, 0.0)
                    poly.set_verts(cube_verts(R))
                    lines.append(f"yaw   {(yaw % 360):7.2f} deg")
                    lines.append(f"pitch {(pitch % 360):7.2f} deg")
                    lines.append("roll   0.00 (2DoF)")
                    lines.append(f"dist  {dist:7.2f} sigma")
                    lines.append(f"ratio {ratio:7.2f}")
                else:
                    lines.append("no pose matched")
                # pose, dist, ratio = nn.query(field)
                # if pose is not None:
                #     yaw = pose["yaw_deg"]
                #     pitch = pose["pitch_deg"]
                #     R = rotation_matrix(yaw, pitch, 0.0)
                #     poly.set_verts(cube_verts(R))
                #     lines.append(f"yaw   {yaw:7.2f} deg")
                #     lines.append(f"pitch {pitch:7.2f} deg")
                #     lines.append("roll   0.00 (2DoF)")
                #     lines.append(f"dist  {dist:7.2f} sigma")
                #     lines.append(f"ratio {ratio:7.2f}")
                # else:
                #     lines.append("no pose matched")
            else:
                lines.append("waiting for field...")

            if reader.error:
                lines.append("")
                lines.append(f"ERROR: {reader.error}")
            elif not reader.connected:
                lines.append("")
                lines.append("daemon not connected")

            info.set_text("\n".join(lines))
            fig.canvas.draw_idle()
            plt.pause(1.0 / args.fps)
    except KeyboardInterrupt:
        pass
    finally:
        reader.stop()
        plt.close(fig)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())