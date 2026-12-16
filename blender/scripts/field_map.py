#!/usr/bin/env python3
"""Record and replay a magnetic-field map for the spatial controller ball.

The cradle carries two magnetometers, a TLE493D and an MLX90393. For a set of
poses (yaw, pitch, roll) the ``record`` command averages both sensors and
appends them to a JSON file. ``evaluate`` runs a leave-one-out
nearest-neighbour recovery over the combined measurement, and ``predict`` does
the same recovery live against the running daemon.

The two sensors are combined into one measurement vector. The distance is
whitened by the noise measured while recording, so a noisy sensor (the
TLE493D is much coarser than the MLX90393) contributes less to the neighbour
selection instead of dominating it.

Conventions
-----------
* Euler angles are degrees, ``R = Rz(yaw) @ Ry(pitch) @ Rx(roll)``, mapping
  the ball frame to the sensor frame.
* Field vectors are millitesla in each sensor's own frame, hard-iron
  compensated by the firmware.

Typical use::

    uv run python scripts/field_map.py record field_map.json
    uv run python scripts/field_map.py evaluate field_map.json
    uv run python scripts/field_map.py predict field_map.json

To use only one sensor, either restrict the evaluator::

    uv run python scripts/field_map.py evaluate field_map.json --sensors mlx

Old map files that only contain ``mean_mt`` (MLX90393) are still readable; the
evaluator then uses that sensor alone.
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
SensorFields = dict[str, Vec3]
NoiseSigma = dict[str, Vec3]

ALL_SENSORS: tuple[str, ...] = ("tle", "mlx")
SENSOR_LABELS = {"tle": "TLE493D", "mlx": "MLX90393"}

#: Warn above these per-axis standard deviations, in millitesla.
NOISY_MT = {"tle": 0.1, "mlx": 0.05}

#: Lower bound on the per-axis noise used for whitening; keeps the distance
#: finite when a pose file contains exact zeros in its standard deviations.
SIGMA_FLOOR_MT = 1e-4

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


def _fmt_sensors(fields: SensorFields, sensors: Sequence[str]) -> str:
    return "  ".join(f"{s}={_fmt(fields[s])}" for s in sensors)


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


# ===== sensor vectors =====


def _field_from_measurement(measurement: daemon_pb2.RotationMeasurement) -> SensorFields:
    """Both sensor readings from one streamed measurement."""

    return {
        "tle": (measurement.tle_x, measurement.tle_y, measurement.tle_z),
        "mlx": (measurement.mlx_x, measurement.mlx_y, measurement.mlx_z),
    }


def _valid(vec: Vec3) -> bool:
    """False for the all-zero padding the firmware emits on a failed read."""

    return all(math.isfinite(c) for c in vec) and any(c != 0.0 for c in vec)


def _parse_sensors(text: str) -> tuple[str, ...]:
    names = tuple(
        dict.fromkeys(part.strip().lower() for part in text.split(",") if part.strip())
    )
    if not names:
        raise SystemExit("--sensors needs at least one sensor")
    unknown = [name for name in names if name not in ALL_SENSORS]
    if unknown:
        raise SystemExit(
            f"unknown sensor(s): {', '.join(unknown)}; "
            f"choose from {', '.join(ALL_SENSORS)}"
        )
    return names


# ===== data file handling =====


def _new_file() -> dict:
    now = datetime.now(timezone.utc).isoformat(timespec="seconds")
    return {
        "meta": {
            "created": now,
            "updated": now,
            "sensors": list(ALL_SENSORS),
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


def _pose_means(pose: dict) -> SensorFields:
    """Per-sensor mean field of one pose, including legacy MLX-only files."""

    out: SensorFields = {
        name: tuple(values["mean_mt"])
        for name, values in pose.get("sensors", {}).items()
        if "mean_mt" in values
    }
    if "mlx" not in out and "mean_mt" in pose:
        out["mlx"] = tuple(pose["mean_mt"])
    return out


def _pose_stds(pose: dict) -> SensorFields:
    """Per-sensor standard deviation of one pose, including legacy files."""

    out: SensorFields = {
        name: tuple(values["std_mt"])
        for name, values in pose.get("sensors", {}).items()
        if "std_mt" in values
    }
    if "mlx" not in out and "std_mt" in pose:
        out["mlx"] = tuple(pose["std_mt"])
    return out


def _available_sensors(poses: Sequence[dict]) -> tuple[str, ...]:
    """Sensors present in every pose, in the canonical order."""

    common: set[str] | None = None
    for pose in poses:
        keys = set(_pose_means(pose))
        common = keys if common is None else common & keys
    if not common:
        return ()
    return tuple(name for name in ALL_SENSORS if name in common)


def _resolve_sensors(spec: str, poses: Sequence[dict]) -> tuple[str, ...]:
    available = _available_sensors(poses)
    if spec.strip().lower() == "auto":
        sensors = available
    else:
        sensors = _parse_sensors(spec)
        missing = [name for name in sensors if name not in available]
        if missing:
            raise SystemExit(
                f"map has no {', '.join(missing)} data "
                f"(available: {', '.join(available) or 'none'})"
            )
    if not sensors:
        raise SystemExit("map has no usable sensor data")
    return sensors


def _sensor_noise(poses: Sequence[dict], sensors: Sequence[str]) -> NoiseSigma:
    """Per-axis noise estimate: median of the recorded per-pose std.

    The median rejects poses that were moving while sampled. The estimate is
    used only to weight the sensors against each other, so its absolute scale
    does not matter.
    """

    sigma: NoiseSigma = {}
    for sensor in sensors:
        axes: list[float] = []
        for axis in range(3):
            values = [
                std[axis]
                for pose in poses
                if (std := _pose_stds(pose).get(sensor)) is not None
                and math.isfinite(std[axis])
                and std[axis] > 0.0
            ]
            if values:
                values.sort()
                axes.append(max(values[len(values) // 2], SIGMA_FLOOR_MT))
            else:
                axes.append(0.01)
        sigma[sensor] = (axes[0], axes[1], axes[2])
    return sigma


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
) -> tuple[SensorFields, SensorFields, int, float]:
    """Sample both sensors together, returning means, stds, count and rate."""

    stream: Iterator[daemon_pb2.RotationMeasurement] = client.rotation_magnetic_field()
    started = time.monotonic()
    values: dict[str, list[Vec3]] = {name: [] for name in ALL_SENSORS}
    first = last = 0.0
    try:
        for measurement in stream:
            now = time.monotonic()
            if now - started < settle:
                continue
            fields = _field_from_measurement(measurement)
            if not all(_valid(fields[name]) for name in ALL_SENSORS):
                # The firmware pads failed MLX reads with zeros; a joint
                # sample is only usable when both sensors answered.
                continue
            if not values["tle"]:
                first = now
            last = now
            for name in ALL_SENSORS:
                values[name].append(fields[name])
            if len(values["tle"]) % 50 == 0:
                print(f"    {len(values['tle'])}/{samples} samples", end="\r", flush=True)
            if len(values["tle"]) >= samples:
                break
    finally:
        cancel = getattr(stream, "cancel", None)
        if cancel is not None:
            cancel()
    print(" " * 40, end="\r")

    if not values["tle"]:
        raise RuntimeError("no magnetic-field measurements received")

    means: SensorFields = {}
    stds: SensorFields = {}
    for name in ALL_SENSORS:
        mean = _mean(values[name])
        means[name] = mean
        stds[name] = _std(values[name], mean)
    duration = max(last - first, 1e-9)
    return means, stds, len(values["tle"]), (len(values["tle"]) - 1) / duration


def cmd_record(args: argparse.Namespace) -> int:
    path = Path(args.file)
    data = load_map(path) if path.exists() else _new_file()
    index = len(data["poses"]) + 1
    print(f"recording into {path} ({index - 1} poses so far)")

    existing = _available_sensors(data["poses"])
    if data["poses"] and set(existing) != set(ALL_SENSORS):
        print(
            "warning: this file has only "
            f"{', '.join(existing) or 'no'} sensor data in its existing poses; "
            "auto evaluation will ignore the other sensor. "
            "Start a new file for a two-sensor map."
        )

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
                means, stds, n, rate = collect(client, args.samples, args.settle)
            except KeyboardInterrupt:
                print("\n  pose discarded")
                continue

            pose: dict = {
                "index": index,
                "yaw_deg": yaw,
                "pitch_deg": pitch,
                "roll_deg": roll,
                "n": n,
                "rate_hz": round(rate, 2),
                "sensors": {
                    name: {
                        "mean_mt": [round(c, 6) for c in means[name]],
                        "std_mt": [round(c, 6) for c in stds[name]],
                        "norm_mt": round(_norm(means[name]), 6),
                    }
                    for name in ALL_SENSORS
                },
                "timestamp": datetime.now(timezone.utc).isoformat(timespec="seconds"),
            }
            # Keep the pre-two-sensor keys for tools that still read them.
            pose["mean_mt"] = pose["sensors"]["mlx"]["mean_mt"]
            pose["std_mt"] = pose["sensors"]["mlx"]["std_mt"]
            pose["norm_mt"] = pose["sensors"]["mlx"]["norm_mt"]

            previous = data["poses"][-1] if data["poses"] else None
            data["poses"].append(pose)
            save_map(path, data)

            for name in ALL_SENSORS:
                print(
                    f"  {SENSOR_LABELS[name]:8s} mean={_fmt(means[name])} mT  "
                    f"|b|={_norm(means[name]):.5f} mT"
                )
                print(f"           std ={_fmt(stds[name])} mT")
                if max(stds[name]) > NOISY_MT[name]:
                    print(
                        f"  warning: {SENSOR_LABELS[name]} is noisy, "
                        "consider redoing this pose"
                    )
            print(f"  {n} samples at {rate:.1f} Hz")

            if previous is not None:
                prev_means = _pose_means(previous)
                deltas = {
                    name: _distance(means[name], prev_means[name])
                    for name in ALL_SENSORS
                    if name in prev_means
                }
                print(
                    "  field change from previous pose: "
                    + ", ".join(
                        f"{name} {delta:.5f} mT" for name, delta in deltas.items()
                    )
                )
                if deltas and max(deltas.values()) < 0.01:
                    print("  warning: field barely changed, did the ball move?")
            print(f"  saved pose {index}")
            index += 1
    return 0


# ===== evaluation =====


def _weighted_distance(
    a: SensorFields, b: SensorFields, sensors: Sequence[str], sigma: NoiseSigma
) -> float:
    """Noise-whitened distance over the selected sensors."""

    total = 0.0
    for name in sensors:
        sa, sb, ss = a[name], b[name], sigma[name]
        for axis in range(3):
            diff = (sa[axis] - sb[axis]) / ss[axis]
            total += diff * diff
    return total**0.5


def _raw_distances(
    a: SensorFields, b: SensorFields, sensors: Sequence[str]
) -> dict[str, float]:
    return {name: _distance(a[name], b[name]) for name in sensors}


def _nearest(
    field: SensorFields,
    poses: Sequence[dict],
    sensors: Sequence[str],
    sigma: NoiseSigma,
    skip: int | None = None,
) -> tuple[dict, float, float]:
    """Closest pose, its whitened distance, and the ratio to the second closest."""

    distances = sorted(
        (_weighted_distance(field, _pose_means(p), sensors, sigma), i)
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

    sensors = _resolve_sensors(args.sensors, poses)
    sigma = _sensor_noise(poses, sensors)
    labels = ", ".join(SENSOR_LABELS[name] for name in sensors)

    print(
        f"{len(poses)} poses, leave-one-out nearest neighbour "
        f"using {labels}"
    )
    print(
        "  noise (median per-pose std): "
        + ", ".join(f"{name} {_fmt(sigma[name])} mT" for name in sensors)
    )

    header = "  idx     yaw   pitch    roll  ->  pred yaw/pitch/roll   error   d_norm"
    header += "".join(f"   d_{name}" for name in sensors)
    header += "   ratio"
    print(header)

    errors: list[float] = []
    for i, pose in enumerate(poses):
        field = _pose_means(pose)
        predicted, dist, ratio = _nearest(field, poses, sensors, sigma, skip=i)
        raw = _raw_distances(field, _pose_means(predicted), sensors)
        error = angular_error_deg(
            euler_to_matrix(pose["yaw_deg"], pose["pitch_deg"], pose["roll_deg"]),
            euler_to_matrix(
                predicted["yaw_deg"], predicted["pitch_deg"], predicted["roll_deg"]
            ),
        )
        errors.append(error)
        row = (
            f"  {i + 1:3d}  {pose['yaw_deg']:6.1f}  {pose['pitch_deg']:5.1f}  "
            f"{pose['roll_deg']:5.1f}  ->  {predicted['yaw_deg']:6.1f}/"
            f"{predicted['pitch_deg']:5.1f}/{predicted['roll_deg']:5.1f}   "
            f"{error:6.1f}  {dist:7.2f}"
        )
        row += "".join(f" {raw[name]:7.4f}" for name in sensors)
        row += f"  {ratio:5.2f}"
        print(row)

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
            (
                _weighted_distance(
                    _pose_means(a), _pose_means(b), sensors, sigma
                ),
                a["index"],
                b["index"],
            )
            for i, a in enumerate(poses)
            for b in poses[i + 1 :]
        ),
        default=None,
    )
    if closest is not None:
        print(
            f"closest pair of poses: {closest[0]:.2f} sigma "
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

    sensors = _resolve_sensors(args.sensors, poses)
    sigma = _sensor_noise(poses, sensors)
    labels = ", ".join(SENSOR_LABELS[name] for name in sensors)

    with SpatialClient(args.socket) as client:
        client.wait_ready()
        print(f"predicting against {len(poses)} poses ({labels}), Ctrl-C to stop")
        count = 0
        stream = client.rotation_magnetic_field()
        try:
            for measurement in stream:
                fields = _field_from_measurement(measurement)
                if not all(_valid(fields[name]) for name in sensors):
                    continue
                field = {name: fields[name] for name in sensors}
                pose, dist, ratio = _nearest(field, poses, sensors, sigma)
                raw = _raw_distances(field, _pose_means(pose), sensors)
                print(
                    f"{_fmt_sensors(field, sensors)}  ->  "
                    f"yaw={pose['yaw_deg']:6.1f} pitch={pose['pitch_deg']:6.1f} "
                    f"roll={pose['roll_deg']:6.1f}  dist={dist:6.2f} sigma  "
                    + " ".join(f"d_{name}={raw[name]:.4f}mT" for name in sensors)
                    + f"  ratio={ratio:4.2f}"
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


def _add_socket(parser: argparse.ArgumentParser) -> None:
    parser.add_argument(
        "--socket",
        default=None,
        help="daemon abstract socket name (default: spatial-daemon)",
    )


def _add_sensors(parser: argparse.ArgumentParser) -> None:
    parser.add_argument(
        "--sensors",
        default="auto",
        metavar="LIST",
        help=(
            "comma-separated sensors to use: tle, mlx, or auto "
            "(all sensors in the map, default)"
        ),
    )


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="field_map", description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    record = sub.add_parser("record", help="sample poses and append them to a file")
    record.add_argument("file", nargs="?", default=DEFAULT_FILE)
    record.add_argument("--samples", type=int, default=250)
    record.add_argument("--settle", type=float, default=1.0)
    _add_socket(record)
    record.set_defaults(func=cmd_record)

    evaluate = sub.add_parser("evaluate", help="leave-one-out pose recovery error")
    evaluate.add_argument("file", nargs="?", default=DEFAULT_FILE)
    _add_sensors(evaluate)
    evaluate.set_defaults(func=cmd_evaluate)

    predict = sub.add_parser("predict", help="recover the pose from the live stream")
    predict.add_argument("file", nargs="?", default=DEFAULT_FILE)
    predict.add_argument("--count", type=int, default=0, help="stop after N samples")
    _add_sensors(predict)
    _add_socket(predict)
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
