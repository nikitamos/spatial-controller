#!/usr/bin/env python3
"""Record and replay a magnetic-field map for the spatial controller ball.

The ball carries two magnets; the MLX90393 sits underneath the cradle. For a
set of poses (yaw, pitch, roll) the ``record`` command averages the measured
field and appends it to a JSON file. ``evaluate`` then runs a leave-one-out
nearest-neighbour recovery to show how well the map separates the poses, and
``predict`` does the same recovery live against the running daemon.

Conventions
-----------
* Euler angles are degrees, ``R = Rz(yaw) @ Ry(pitch) @ Rx(roll)``, mapping
  the ball frame to the sensor frame.
* Field vectors are millitesla in the sensor frame, hard-iron compensated by
  the firmware.

Typical use::

    uv run python scripts/field_map.py record field_map.json
    uv run python scripts/field_map.py evaluate field_map.json
    uv run python scripts/field_map.py predict field_map.json
"""

from __future__ import annotations

import argparse
import json
import math
import os
import sys
import time
from collections.abc import Iterator, Sequence
from datetime import datetime, timezone
from pathlib import Path

import grpc

from spatial_blender import SpatialClient
from spatial_blender.proto import daemon_pb2

Vec3 = tuple[float, float, float]
Matrix = list[list[float]]

DEFAULT_FILE = "field_map.json"
EULER_NOTE = "R = Rz(yaw) @ Ry(pitch) @ Rx(roll), degrees, ball frame -> sensor frame"


# ===== small vector/matrix helpers =====


def _mean(samples: Sequence[Vec3]) -> Vec3:
    n = len(samples)
    return (
        sum(s[0] for s in samples) / n,
        sum(s[1] for s in samples) / n,
        sum(s[2] for s in samples) / n,
    )


def _std(samples: Sequence[Vec3], mean: Vec3) -> Vec3:
    n = len(samples)
    return (
        (sum((s[0] - mean[0]) ** 2 for s in samples) / n) ** 0.5,
        (sum((s[1] - mean[1]) ** 2 for s in samples) / n) ** 0.5,
        (sum((s[2] - mean[2]) ** 2 for s in samples) / n) ** 0.5,
    )


def _distance(a: Vec3, b: Vec3) -> float:
    return ((a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2 + (a[2] - b[2]) ** 2) ** 0.5


def _norm(a: Vec3) -> float:
    return (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]) ** 0.5


def _fmt(v: Vec3) -> str:
    return f"({v[0]:+.5f}, {v[1]:+.5f}, {v[2]:+.5f})"


def euler_to_matrix(yaw: float, pitch: float, roll: float) -> Matrix:
    """Rz(yaw) @ Ry(pitch) @ Rx(roll), in degrees."""

    cy, sy = math.cos(math.radians(yaw)), math.sin(math.radians(yaw))
    cp, sp = math.cos(math.radians(pitch)), math.sin(math.radians(pitch))
    cr, sr = math.cos(math.radians(roll)), math.sin(math.radians(roll))
    return [
        [cy * cp, cy * sp * sr - sy * cr, cy * sp * cr + sy * sr],
        [sy * cp, sy * sp * sr + cy * cr, sy * sp * cr - cy * sr],
        [-sp, cp * sr, cp * cr],
    ]


def angular_error_deg(a: Matrix, b: Matrix) -> float:
    """Geodesic angle between two rotation matrices."""

    trace = sum(a[j][i] * b[j][i] for i in range(3) for j in range(3))
    return math.degrees(math.acos(max(-1.0, min(1.0, (trace - 1.0) / 2.0))))


# ===== data file handling =====


def _new_file() -> dict:
    now = datetime.now(timezone.utc).isoformat(timespec="seconds")
    return {
        "meta": {
            "created": now,
            "updated": now,
            "sensor": "MLX90393",
            "units": "mT",
            "euler": EULER_NOTE,
        },
        "poses": [],
    }


def load_map(path: Path) -> dict:
    if not path.exists():
        raise SystemExit(f"{path} does not exist, record some poses first")
    with path.open() as f:
        data = json.load(f)
    if not data.get("poses"):
        raise SystemExit(f"{path} contains no poses")
    return data


def save_map(path: Path, data: dict) -> None:
    data["meta"]["updated"] = datetime.now(timezone.utc).isoformat(timespec="seconds")
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(data, indent=2) + "\n")
    os.replace(tmp, path)


# ===== recording =====


def _ask_float(prompt: str) -> float | None:
    while True:
        raw = input(prompt).strip().replace(",", ".")
        if not raw:
            return None
        try:
            return float(raw)
        except ValueError:
            print("  not a number, try again")


def collect(
    client: SpatialClient, samples: int, settle: float
) -> tuple[Vec3, Vec3, int, float]:
    """Sample the MLX field, returning mean, std, count and rate in Hz."""

    stream: Iterator[daemon_pb2.RotationMeasurement] = client.rotation_magnetic_field()
    started = time.monotonic()
    values: list[Vec3] = []
    first = last = 0.0
    try:
        for measurement in stream:
            now = time.monotonic()
            if now - started < settle:
                continue
            vec = (measurement.mlx_x, measurement.mlx_y, measurement.mlx_z)
            if vec == (0.0, 0.0, 0.0):
                # The firmware pads failed MLX reads with zeros.
                continue
            if not values:
                first = now
            last = now
            values.append(vec)
            if len(values) % 50 == 0:
                print(f"    {len(values)}/{samples} samples", end="\r", flush=True)
            if len(values) >= samples:
                break
    finally:
        cancel = getattr(stream, "cancel", None)
        if cancel is not None:
            cancel()
    print(" " * 40, end="\r")

    if not values:
        raise RuntimeError("no MLX measurements received")

    mean = _mean(values)
    std = _std(values, mean)
    duration = max(last - first, 1e-9)
    return mean, std, len(values), (len(values) - 1) / duration


def cmd_record(args: argparse.Namespace) -> int:
    path = Path(args.file)
    data = load_map(path) if path.exists() else _new_file()
    index = len(data["poses"]) + 1
    print(f"recording into {path} ({index - 1} poses so far)")

    with SpatialClient(args.socket) as client:
        client.wait_ready()
        while True:
            print(f"\npose {index}")
            yaw = _ask_float("  yaw (deg, empty to finish): ")
            if yaw is None:
                break
            pitch = _ask_float("  pitch (deg) [0]: ") or 0.0
            roll = _ask_float("  roll (deg) [0]: ") or 0.0

            print(
                f"  holding still, {args.samples} samples "
                f"(discarding {args.settle:g} s)..."
            )
            try:
                mean, std, n, rate = collect(client, args.samples, args.settle)
            except KeyboardInterrupt:
                print("\n  pose discarded")
                continue

            pose = {
                "index": index,
                "yaw_deg": yaw,
                "pitch_deg": pitch,
                "roll_deg": roll,
                "n": n,
                "rate_hz": round(rate, 2),
                "mean_mt": [round(c, 6) for c in mean],
                "std_mt": [round(c, 6) for c in std],
                "norm_mt": round(_norm(mean), 6),
                "timestamp": datetime.now(timezone.utc).isoformat(timespec="seconds"),
            }
            data["poses"].append(pose)
            save_map(path, data)

            print(f"  mean={_fmt(mean)} mT  |b|={_norm(mean):.5f} mT")
            print(f"  std ={_fmt(std)} mT  at {rate:.1f} Hz")
            if max(std) > 0.05:
                print("  warning: noisy, consider redoing this pose")
            if len(data["poses"]) > 1:
                delta = _distance(mean, tuple(data["poses"][-2]["mean_mt"]))
                print(f"  field change from previous pose: {delta:.5f} mT")
                if delta < 0.01:
                    print("  warning: field barely changed, did the ball move?")
            print(f"  saved pose {index}")
            index += 1
    return 0


# ===== evaluation =====


def _nearest(
    field: Vec3, poses: Sequence[dict], skip: int | None = None
) -> tuple[dict, float, float]:
    """Closest pose, its distance, and the ratio to the second closest."""

    distances = sorted(
        (_distance(field, tuple(p["mean_mt"])), i)
        for i, p in enumerate(poses)
        if i != skip
    )
    best_dist, best_i = distances[0]
    second = distances[1][0] if len(distances) > 1 else float("inf")
    return poses[best_i], best_dist, (second / best_dist if best_dist else float("inf"))


def cmd_evaluate(args: argparse.Namespace) -> int:
    data = load_map(Path(args.file))
    poses = data["poses"]
    if len(poses) < 3:
        print("need at least 3 poses to evaluate", file=sys.stderr)
        return 1

    print(f"{len(poses)} poses, leave-one-out nearest neighbour in field space")
    print("  idx     yaw   pitch    roll  ->  pred yaw/pitch/roll   error    dist   ratio")

    errors: list[float] = []
    for i, pose in enumerate(poses):
        predicted, dist, ratio = _nearest(tuple(pose["mean_mt"]), poses, skip=i)
        error = angular_error_deg(
            euler_to_matrix(pose["yaw_deg"], pose["pitch_deg"], pose["roll_deg"]),
            euler_to_matrix(
                predicted["yaw_deg"], predicted["pitch_deg"], predicted["roll_deg"]
            ),
        )
        errors.append(error)
        print(
            f"  {i + 1:3d}  {pose['yaw_deg']:6.1f}  {pose['pitch_deg']:5.1f}  "
            f"{pose['roll_deg']:5.1f}  ->  {predicted['yaw_deg']:6.1f}/"
            f"{predicted['pitch_deg']:5.1f}/{predicted['roll_deg']:5.1f}   "
            f"{error:6.1f}  {dist:.4f}  {ratio:4.2f}"
        )

    errors.sort()
    median = errors[len(errors) // 2]
    p90 = errors[min(len(errors) - 1, int(0.9 * len(errors)))]
    within = sum(1 for e in errors if e <= 20.0)
    print(
        f"\nerror: median {median:.1f} deg, p90 {p90:.1f} deg, "
        f"max {errors[-1]:.1f} deg, within 20 deg: {within}/{len(errors)}"
    )

    closest = min(
        (
            (_distance(tuple(a["mean_mt"]), tuple(b["mean_mt"])), a["index"], b["index"])
            for i, a in enumerate(poses)
            for b in poses[i + 1 :]
        ),
        default=None,
    )
    if closest is not None:
        print(
            f"closest pair of poses: {closest[0]:.4f} mT "
            f"(poses {closest[1]} and {closest[2]})"
        )
    return 0


# ===== live recovery =====


def cmd_predict(args: argparse.Namespace) -> int:
    data = load_map(Path(args.file))
    poses = data["poses"]
    if len(poses) < 1:
        print("no poses in the map", file=sys.stderr)
        return 1

    with SpatialClient(args.socket) as client:
        client.wait_ready()
        print(f"predicting against {len(poses)} poses, Ctrl-C to stop")
        count = 0
        stream = client.rotation_magnetic_field()
        try:
            for measurement in stream:
                field = (measurement.mlx_x, measurement.mlx_y, measurement.mlx_z)
                if field == (0.0, 0.0, 0.0):
                    continue
                pose, dist, ratio = _nearest(field, poses)
                print(
                    f"b={_fmt(field)} mT  ->  yaw={pose['yaw_deg']:6.1f} "
                    f"pitch={pose['pitch_deg']:6.1f} roll={pose['roll_deg']:6.1f}  "
                    f"dist={dist:.4f} mT  ratio={ratio:4.2f}"
                )
                count += 1
                if args.count and count >= args.count:
                    break
        except KeyboardInterrupt:
            pass
        finally:
            cancel = getattr(stream, "cancel", None)
            if cancel is not None:
                cancel()
    return 0


# ===== entry point =====


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="field_map", description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    def common(p: argparse.ArgumentParser) -> None:
        p.add_argument(
            "--socket",
            default=None,
            help="daemon abstract socket name (default: spatial-daemon)",
        )

    record = sub.add_parser("record", help="sample poses and append them to a file")
    record.add_argument("file", nargs="?", default=DEFAULT_FILE)
    record.add_argument("--samples", type=int, default=250)
    record.add_argument("--settle", type=float, default=1.0)
    common(record)
    record.set_defaults(func=cmd_record)

    evaluate = sub.add_parser("evaluate", help="leave-one-out pose recovery error")
    evaluate.add_argument("file", nargs="?", default=DEFAULT_FILE)
    evaluate.set_defaults(func=cmd_evaluate)

    predict = sub.add_parser("predict", help="recover the pose from the live stream")
    predict.add_argument("file", nargs="?", default=DEFAULT_FILE)
    predict.add_argument("--count", type=int, default=0, help="stop after N samples")
    common(predict)
    predict.set_defaults(func=cmd_predict)

    return parser


def main(argv: list[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)
    try:
        return args.func(args)
    except grpc.FutureTimeoutError:
        socket = getattr(args, "socket", None) or "spatial-daemon"
        print(f"daemon is not reachable at {socket}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
