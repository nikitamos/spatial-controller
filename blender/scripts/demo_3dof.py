#!/usr/bin/env python3
"""Simple 3DoF orientation demo: cube follows the ball (yaw + pitch + roll).

Uses 3D NN over all sweep poses (both pitch-sweeps and roll-sweeps).
Hysteresis penalty is on all three angles. In the corner, "src" tells
you where the winning pose came from: "roll sweep" means roll is
data-backed; "pitch sweep (assumed 0)" means we're in a (yaw, pitch)
region with no roll data yet — roll shown as 0 is a guess.
"""

from __future__ import annotations

import argparse
import math
import os
import sys
from pathlib import Path

import numpy as np

from spatial_blender.client import DEFAULT_SOCKET_PATH, SOCKET_ENV_VAR

_THIS_DIR = Path(__file__).resolve().parent
if str(_THIS_DIR) not in sys.path:
    sys.path.insert(0, str(_THIS_DIR))

from field_map import (  # noqa: E402
    DEFAULT_FILE,
    _resolve_sensors,
    _sensor_noise,
    load_map,
)
from demo_2dof import (  # noqa: E402
    FieldReader,
    NearestPose,
    angle_diff_deg,
    make_cube,
    rotation_matrix,
)


class Tracker3D:
    """3-angle NN tracker: hysteresis + interpolation + EMA."""

    def __init__(self, nn, hysteresis_weight=5.0, top_k=6, smooth=0.7, interpolate=True):
        self.nn = nn
        self.k = top_k
        self.w = hysteresis_weight
        self.smooth = smooth
        self.interpolate = interpolate
        self.prev_yaw = None
        self.prev_pitch = None
        self.prev_roll = None
        self.last_winner = None

    def update(self, field):
        candidates = self.nn.top_k(field, self.k)
        if not candidates:
            return None

        if self.prev_yaw is None:
            winner_pose, winner_dist, winner_ratio = candidates[0]
        else:
            best = None
            for pose, d, r in candidates:
                dy = abs(angle_diff_deg(pose["yaw_deg"], self.prev_yaw))
                dp = abs(angle_diff_deg(pose["pitch_deg"], self.prev_pitch))
                dr = abs(angle_diff_deg(pose.get("roll_deg", 0.0), self.prev_roll))
                score = d + self.w * (dy / 20.0 + dp / 3.0 + dr / 3.0)
                if best is None or score < best[0]:
                    best = (score, pose, d, r)
            _, winner_pose, winner_dist, winner_ratio = best

        self.last_winner = winner_pose
        wy = winner_pose["yaw_deg"]
        wp = winner_pose["pitch_deg"]
        wr = winner_pose.get("roll_deg", 0.0)

        if self.interpolate:
            close = [(winner_pose, winner_dist)]
            for p, d, _ in candidates:
                if p is winner_pose:
                    continue
                if (
                    abs(angle_diff_deg(p["yaw_deg"], wy)) < 30.0
                    and abs(angle_diff_deg(p["pitch_deg"], wp)) < 30.0
                    and abs(angle_diff_deg(p.get("roll_deg", 0.0), wr)) < 30.0
                    and d < winner_dist * 3.0
                ):
                    close.append((p, d))
            if len(close) >= 2:
                weights = [1.0 / (d + 1e-6) for _, d in close]
                total = sum(weights)
                yaw = wy + sum(w * angle_diff_deg(p["yaw_deg"], wy)
                               for (p, _), w in zip(close, weights)) / total
                pitch = wp + sum(w * angle_diff_deg(p["pitch_deg"], wp)
                                 for (p, _), w in zip(close, weights)) / total
                roll = wr + sum(w * angle_diff_deg(p.get("roll_deg", 0.0), wr)
                                for (p, _), w in zip(close, weights)) / total
            else:
                yaw, pitch, roll = wy, wp, wr
        else:
            yaw, pitch, roll = wy, wp, wr

        if self.prev_yaw is not None and self.smooth < 1.0:
            yaw = self.prev_yaw + self.smooth * angle_diff_deg(yaw, self.prev_yaw)
            pitch = self.prev_pitch + self.smooth * angle_diff_deg(pitch, self.prev_pitch)
            roll = self.prev_roll + self.smooth * angle_diff_deg(roll, self.prev_roll)
            yaw %= 360.0
            pitch %= 360.0
            roll %= 360.0

        self.prev_yaw = yaw
        self.prev_pitch = pitch
        self.prev_roll = roll
        return yaw, pitch, roll, winner_dist, winner_ratio


def winner_has_roll_data(pose) -> bool:
    return "_roll" in pose.get("sweep_id", "")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("file", nargs="?", default=DEFAULT_FILE)
    parser.add_argument("--socket", default=None)
    parser.add_argument("--sensors", default="auto")
    parser.add_argument("--fps", type=float, default=20.0)
    parser.add_argument("--hysteresis", type=float, default=5.0)
    parser.add_argument("--smooth", type=float, default=0.7)
    args = parser.parse_args(argv)

    socket_path = args.socket or os.environ.get(SOCKET_ENV_VAR, DEFAULT_SOCKET_PATH)

    data = load_map(Path(args.file))
    all_poses = data["poses"]
    sensors = _resolve_sensors(args.sensors, all_poses)
    sigma = _sensor_noise(all_poses, sensors)

    poses = [p for p in all_poses if p.get("source") == "sweep"]
    n_pitch = sum(1 for p in poses if p.get("sweep_id", "").endswith("_pitch"))
    n_roll = sum(1 for p in poses if "_roll" in p.get("sweep_id", ""))

    nn = NearestPose(poses, sensors, sigma)
    tracker = Tracker3D(
        nn,
        hysteresis_weight=args.hysteresis,
        top_k=6,
        smooth=args.smooth,
        interpolate=True,
    )

    print(f"loaded {len(poses)} sweep poses: {n_pitch} pitch, {n_roll} roll")
    print(f"sensors: {', '.join(sensors)}")
    if n_roll == 0:
        print("WARNING: no roll-sweep data — roll will stay at 0")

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
    ax.plot([-1.2, 1.2], [0, 0], [0, 0], "r-", alpha=0.35, lw=0.8)
    ax.plot([0, 0], [-1.2, 1.2], [0, 0], "g-", alpha=0.35, lw=0.8)
    ax.plot([0, 0], [0, 0], [-1.2, 1.2], "b-", alpha=0.35, lw=0.8)

    vertices, faces = make_cube(0.7)
    face_colors = ["#1f77b4", "#2ca02c", "#ff7f0e", "#d62728", "#9467bd", "#8c564b"]

    def cube_verts(rot):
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

    info = ax.text2D(0.02, 0.98, "", transform=ax.transAxes, va="top", ha="left",
                     family="monospace", fontsize=9)
    fig.suptitle("Spatial 3DoF demo", fontsize=12)

    try:
        while plt.fignum_exists(fig.number):
            field, _ = reader.latest()
            lines = []
            if field is not None:
                result = tracker.update(field)
                if result is not None:
                    yaw, pitch, roll, dist, ratio = result
                    winner = tracker.last_winner
                    roll_src = (
                        "roll sweep" if winner_has_roll_data(winner)
                        else "pitch sweep (assumed 0)"
                    )
                    R = rotation_matrix(yaw, pitch, roll)
                    poly.set_verts(cube_verts(R))
                    lines.append(f"yaw   {yaw:7.2f}")
                    lines.append(f"pitch {pitch:7.2f}")
                    lines.append(f"roll  {roll:7.2f}")
                    lines.append(f"  src: {roll_src}")
                    lines.append(f"dist  {dist:7.2f} sigma")
                    lines.append(f"ratio {ratio:7.2f}")
                else:
                    lines.append("no pose matched")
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