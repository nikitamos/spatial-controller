#!/usr/bin/env python3
"""Record and replay a magnetic-field map for the spatial controller ball.

The cradle carries two magnetometers, a TLE493D and an MLX90393. For a set of
poses (yaw, pitch, roll) the ``record`` command averages both sensors and
appends them to a JSON file. ``sweep`` records a continuous rotation around
pitch as a row of poses at a fixed yaw. ``evaluate`` runs a leave-one-out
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
    uv run python scripts/field_map.py sweep field_map.json --yaw 0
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


def _positive_int(value: str) -> int:
    try:
        number = int(value)
    except ValueError as exc:
        raise argparse.ArgumentTypeError("must be an integer") from exc
    if number < 2:
        raise argparse.ArgumentTypeError("must be at least 2")
    return number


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
    meta = data.setdefault("meta", {})
    meta["updated"] = datetime.now(timezone.utc).isoformat(timespec="seconds")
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


# ===== sweep =====
def cmd_sweep(args: argparse.Namespace) -> int:
    """Record a continuous rotation sweep into a 2D (yaw x pitch) map.

    Samples are binned by **cumulative arc length in the whitened field
    space**, not by time. This handles the natural way a human rotates a
    ball: pauses to re-grip, variable speed, brief hesitations. During a
    pause the field barely changes, so arc length does not grow and no
    bins are consumed. During a rapid rotation, arc length grows
    proportionally to the actual motion.

    Protocol:
      1. User places the ball at (yaw, pitch=0, roll=0), presses Enter.
      2. Script settles for args.settle seconds, records B_start and noise.
      3. User rotates ~360 deg around pitch, pausing if needed. Press Ctrl-C
         when done.
      4. Script trims leading reaction time, computes cumulative arc length
         with pause suppression, and bins uniformly by arc length.
      5. Validation: end field should be near B_start. If not, the script
         warns and asks before writing.
    """
    path = Path(args.file)
    data = load_map(path) if path.exists() else _new_file()
    sensors = ALL_SENSORS
    axis = args.axis
    fixed_pitch = args.pitch if axis == "roll" else 0.0
    arc_start = args.arc_start
    arc_end = args.arc_end
    is_arc = arc_start is not None and arc_end is not None
    if is_arc:
        if axis != "roll":
            print("warning: --arc-start/--arc-end only meaningful with --axis roll")
        arc_span = (arc_end - arc_start) % 360.0
        if arc_span == 0:
            arc_span = 360.0
        if args.bins == 120:  # user didn't override — auto-scale
            args.bins = max(2, int(round(120 * arc_span / 360)))
            print(f"  auto --bins {args.bins} (arc_span={arc_span:g}°)")
    else:
        arc_span = 360.0

    if axis == "roll":
        print(f"sweep: yaw={args.yaw:g}, pitch={fixed_pitch:g} (fixed), "
              f"axis={axis}, bins={args.bins}")
    else:
        print(f"sweep: yaw={args.yaw:g} deg, axis={axis}, bins={args.bins}")
    print(f"   file={path}, {len(data['poses'])} existing poses")
    existing = _available_sensors(data["poses"])
    if data["poses"] and set(existing) != set(ALL_SENSORS):
        print(
            "warning: this file has only "
            f"{', '.join(existing) or 'no'} sensor data in its existing "
            "poses; auto evaluation will ignore the other sensor. "
            "Start a new file for a two-sensor map."
        )
    print(f"   place the ball at yaw={args.yaw:g}, pitch=0, roll=0")
    input("   press Enter when ready to record the start position... ")

    with SpatialClient(args.socket) as client:
        client.wait_ready()
        stream = client.rotation_magnetic_field()
        stream_iter = iter(stream)
        try:
            # ---- Phase 1: settle ----
            print(f"settling for {args.settle:g} s...")
            settle_samples: list[tuple[int, SensorFields]] = []
            first_ts: int | None = None
            while True:
                try:
                    m = next(stream_iter)
                except StopIteration:
                    print("stream ended unexpectedly", file=sys.stderr)
                    return 1
                fields = _field_from_measurement(m)
                if not all(_valid(fields[name]) for name in sensors):
                    continue
                ts = m.timestamp_micros
                if first_ts is None:
                    first_ts = ts
                settle_samples.append((ts, fields))
                if (ts - first_ts) / 1e6 >= args.settle and len(settle_samples) >= 10:
                    break
                if (ts - first_ts) / 1e6 > args.settle * 3:
                    print(
                        f"warning: settle extended to "
                        f"{(ts - first_ts) / 1e6:.1f} s "
                        f"({len(settle_samples)} samples)",
                        file=sys.stderr,
                    )
                    break

            if not settle_samples:
                print("no valid samples during settle", file=sys.stderr)
                return 1

            means_start = {
                name: _mean([f[name] for _, f in settle_samples])
                for name in sensors
            }
            stds_start = {
                name: _std([f[name] for _, f in settle_samples], means_start[name])
                for name in sensors
            }
            SIGMA_FLOOR = 0.01
            sigma: NoiseSigma = {
                name: tuple(
                    max(stds_start[name][a], SIGMA_FLOOR) for a in range(3)
                )
                for name in sensors
            }

            print(f"start field: {_fmt_sensors(means_start, sensors)}")
            print(
                "start sigma: "
                + "  ".join(f"{n} {_fmt(stds_start[n])}" for n in sensors)
            )

            # Noise floor for pause detection: median distance between
            # consecutive settle samples.
            settle_d: list[float] = []
            for i in range(1, len(settle_samples)):
                settle_d.append(
                    _weighted_distance(
                        settle_samples[i][1], settle_samples[i - 1][1],
                        sensors, sigma,
                    )
                )
            settle_d.sort()
            d_noise = settle_d[len(settle_d) // 2] if settle_d else 0.1
            D_PAUSE = 3.0 * d_noise
            print(
                f"distance noise: {d_noise:.2f} sigma  ->  pause threshold "
                f"{D_PAUSE:.2f} sigma"
            )

            # ---- Phase 2: sweep ----
            if is_arc:
                print(f"\n>>> GO!  rotate roll from {arc_start:g}° to {arc_end:g}°  <<<")
                print("    pause OK within arc. Ctrl-C when you reach the end.")
            else:
                print(f"\n>>> GO!  rotate the ball ~360 deg around {axis}  <<<")
                print("    pauses to re-grip are OK. Ctrl-C when done.")

            sweep_samples: list[tuple[int, SensorFields]] = []
            max_dist = 0.0
            sweep_first_ts: int | None = None
            stop_reason = "user_stop"

            try:
                while True:
                    try:
                        m = next(stream_iter)
                    except StopIteration:
                        print("\nstream ended unexpectedly", file=sys.stderr)
                        stop_reason = "stream_end"
                        break
                    fields = _field_from_measurement(m)
                    if not all(_valid(fields[name]) for name in sensors):
                        continue
                    ts = m.timestamp_micros
                    if sweep_first_ts is None:
                        sweep_first_ts = ts
                    sweep_samples.append((ts, fields))
                    dist = _weighted_distance(fields, means_start, sensors, sigma)
                    max_dist = max(max_dist, dist)
                    elapsed = (ts - sweep_first_ts) / 1e6
                    if elapsed > args.max_duration:
                        print(
                            f"\nwarning: max_duration {args.max_duration:g} s "
                            "reached",
                            file=sys.stderr,
                        )
                        stop_reason = "max_duration"
                        break
                    if len(sweep_samples) % 50 == 0:
                        print(
                            f"    {elapsed:5.1f} s  "
                            f"{len(sweep_samples):4d} samples  "
                            f"dist={dist:6.1f}  ",
                            end="\r",
                            flush=True,
                        )
            except KeyboardInterrupt:
                print("\ninterrupted by user")
                stop_reason = "user_stop"

            print()

            if not sweep_samples:
                print("no samples collected", file=sys.stderr)
                return 1

            # ---- Phase 3: trim leading reaction time ----
            START_TRIM_SIGMA = 5.0
            first_motion = 0
            for i, (_, f) in enumerate(sweep_samples):
                if (
                    _weighted_distance(f, means_start, sensors, sigma)
                    > START_TRIM_SIGMA
                ):
                    first_motion = max(0, i - 1)
                    break
            motion = sweep_samples[first_motion:]
            if len(motion) < 10:
                print(
                    f"motion has only {len(motion)} samples; sweep too short",
                    file=sys.stderr,
                )
                return 1

            # ---- Phase 4: arc length with pause suppression ----
            arc: list[float] = [0.0]
            for i in range(1, len(motion)):
                d = _weighted_distance(
                    motion[i][1], motion[i - 1][1], sensors, sigma
                )
                if d < D_PAUSE:
                    d = 0.0
                arc.append(arc[-1] + d)

            # Trim trailing pause samples: those that did not grow the arc.
            last_motion_idx = len(arc) - 1
            while (
                last_motion_idx > 0
                and arc[last_motion_idx] == arc[last_motion_idx - 1]
            ):
                last_motion_idx -= 1
            motion = motion[: last_motion_idx + 1]
            arc = arc[: last_motion_idx + 1]

            total_arc = arc[-1]
            if total_arc <= 0.0:
                print("no motion detected in sweep", file=sys.stderr)
                return 1

            # ---- Phase 5: validate return to start ----
            end_to_start = _weighted_distance(
                motion[-1][1], means_start, sensors, sigma
            )
            ratio = end_to_start / max_dist if max_dist > 0 else float("inf")

            print(
                f"motion: {len(motion)} samples, "
                f"total arc {total_arc:.1f} sigma"
            )
            print(
                f"end->start: {end_to_start:.1f} sigma  "
                f"(max dist: {max_dist:.1f} sigma, ratio {ratio:.2f})"
            )

            if ratio > 0.4 and not is_arc:
                print(
                    f"warning: end field is {ratio * 100:.0f}% of max deviation "
                    "from start. The sweep may not have completed a full 360 "
                    "deg rotation.",
                    file=sys.stderr,
                )
                ans = input(
                    "  write the poses anyway? (Enter=no, y=yes): "
                ).strip().lower()
                if ans != "y":
                    print("  aborted, file unchanged")
                    return 1

            # ---- Phase 6: bin by arc length ----
            n_bins = args.bins
            bins: list[list[SensorFields]] = [[] for _ in range(n_bins)]
            for i, (_, f) in enumerate(motion):
                frac = arc[i] / total_arc
                idx = min(n_bins - 1, max(0, int(frac * n_bins)))
                bins[idx].append(f)

            sweep_id = (
                f"{datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%S')}"
                f"_yaw{args.yaw:g}_{axis}"
            )
            if is_arc:
                sweep_id += f"_arc{arc_start:g}_{arc_end:g}"

            empty_bins = 0
            sample_counts: list[int] = []
            new_poses: list[dict] = []
            pose_index = len(data["poses"]) + 1

            for i, samples_in_bin in enumerate(bins):
                if not samples_in_bin:
                    empty_bins += 1
                    continue
                if axis == "pitch":
                    pitch_deg = (i + 0.5) * 360.0 / n_bins
                    roll_deg = 0.0
                else:
                    pitch_deg = fixed_pitch
                    if is_arc:
                        roll_deg = (arc_start + (i + 0.5) * arc_span / n_bins) % 360.0
                    else:
                        roll_deg = (i + 0.5) * 360.0 / n_bins
                means = {
                    name: _mean([f[name] for f in samples_in_bin])
                    for name in sensors
                }
                stds = {
                    name: _std([f[name] for f in samples_in_bin], means[name])
                    for name in sensors
                }
                pose: dict = {
                    "index": pose_index,
                    "yaw_deg": float(args.yaw),
                    "pitch_deg": pitch_deg,
                    "roll_deg": roll_deg,
                    "n": len(samples_in_bin),
                    "source": "sweep",
                    "sweep_id": sweep_id,
                    "sensors": {
                        name: {
                            "mean_mt": [round(c, 6) for c in means[name]],
                            "std_mt": [round(c, 6) for c in stds[name]],
                            "norm_mt": round(_norm(means[name]), 6),
                        }
                        for name in sensors
                    },
                    "timestamp": datetime.now(timezone.utc).isoformat(
                        timespec="seconds"
                    ),
                }
                pose["mean_mt"] = pose["sensors"]["mlx"]["mean_mt"]
                pose["std_mt"] = pose["sensors"]["mlx"]["std_mt"]
                pose["norm_mt"] = pose["sensors"]["mlx"]["norm_mt"]
                new_poses.append(pose)
                pose_index += 1
                sample_counts.append(len(samples_in_bin))

            if not new_poses:
                print("no usable bins", file=sys.stderr)
                return 1

            sweep_meta = {
                "sweep_id": sweep_id,
                "yaw_deg": float(args.yaw),
                "axis": axis,
                "bins": n_bins,
                "pitch_fixed_deg": fixed_pitch if axis == "roll" else None,
                "arc_start_deg": arc_start if is_arc else None,
                "arc_end_deg": arc_end if is_arc else None,
                "poses_written": len(new_poses),
                "empty_bins": empty_bins,
                "stop_reason": stop_reason,
                "return_ratio": round(ratio, 3),
                "end_to_start_sigma": round(end_to_start, 2),
                "max_dist_sigma": round(max_dist, 2),
                "total_arc_sigma": round(total_arc, 1),
                "pause_threshold_sigma": round(D_PAUSE, 2),
                "samples_per_bin": {
                    "min": min(sample_counts),
                    "median": sorted(sample_counts)[len(sample_counts) // 2],
                    "max": max(sample_counts),
                },
                "notes": (
                    "Bins are assigned by cumulative arc length in whitened "
                    "field space, not by time. Pauses do not consume bins. "
                    "pitch_deg is a proxy for true angle; nonlinearity of "
                    "|dB/dtheta| means bin centers are not uniformly spaced "
                    "in true angle. This does not affect NN lookup."
                ),
                "timestamp": datetime.now(timezone.utc).isoformat(timespec="seconds"),
            }

            data["poses"].extend(new_poses)
            data.setdefault("meta", {}).setdefault("sweeps", []).append(sweep_meta)
            save_map(path, data)

            print(
                f"wrote {len(new_poses)} poses ({empty_bins} empty bins) "
                f"to {path}"
            )
            print(
                f"   samples/bin: min={min(sample_counts)}, "
                f"median={sweep_meta['samples_per_bin']['median']}, "
                f"max={max(sample_counts)}"
            )
            if empty_bins > max(3, n_bins * 0.1):
                print(
                    f"warning: {empty_bins}/{n_bins} empty bins — rotation "
                    "may be too fast, or rate too low",
                    file=sys.stderr,
                )
            return 0

        except KeyboardInterrupt:
            print("\naborted")
            return 130
        finally:
            cancel = getattr(stream, "cancel", None)
            if cancel is not None:
                cancel()

def cmd_roll_sample(args: argparse.Namespace) -> int:
    """Record 4 roll samples at each (yaw, pitch) grid point.

    For each (yaw, pitch) in --yaws × --pitches, user places the ball
    at roll ∈ --rolls (default 0/90/180/270). Each pose is stored with
    source="roll_sample" and roll_id="roll_y{yaw}_p{pitch}".

    After recording 4 rolls at a grid point, prints "distinguishability"
    (min pairwise distance between the 4 field vectors, in sigma). If
    < 10σ, roll is likely undetectable at this (yaw, pitch) — warning.
    """
    path = Path(args.file)
    data = load_map(path) if path.exists() else _new_file()
    sensors = ALL_SENSORS

    yaws = [float(x) for x in args.yaws.split(",")]
    pitches = [float(x) for x in args.pitches.split(",")]
    rolls = [float(x) for x in args.rolls.split(",")]

    with SpatialClient(args.socket) as client:
        client.wait_ready()
        for yaw in yaws:
            for pitch in pitches:
                roll_id = f"roll_y{yaw:g}_p{pitch:g}"
                existing = [p for p in data["poses"] if p.get("roll_id") == roll_id]

                print(f"\n=== {roll_id} ===")
                if existing and not args.force:
                    print(f"  {len(existing)} samples exist; use --force to overwrite")
                    continue
                if existing:
                    data["poses"] = [p for p in data["poses"] if p.get("roll_id") != roll_id]
                    print(f"  removed {len(existing)} existing")

                recorded: list[dict] = []
                for roll in rolls:
                    print(f"\n  place ball: yaw={yaw:g}, pitch={pitch:g}, roll={roll:g}")
                    input("  press Enter when ready... ")
                    print(f"  recording {args.samples} samples...")
                    try:
                        means, stds, n, rate = collect(client, args.samples, args.settle)
                    except KeyboardInterrupt:
                        print("  skip")
                        continue

                    pose = {
                        "index": len(data["poses"]) + 1,
                        "yaw_deg": yaw,
                        "pitch_deg": pitch,
                        "roll_deg": roll,
                        "n": n,
                        "rate_hz": round(rate, 2),
                        "source": "roll_sample",
                        "roll_id": roll_id,
                        "sensors": {
                            name: {
                                "mean_mt": [round(c, 6) for c in means[name]],
                                "std_mt": [round(c, 6) for c in stds[name]],
                                "norm_mt": round(_norm(means[name]), 6),
                            }
                            for name in sensors
                        },
                        "timestamp": datetime.now(timezone.utc).isoformat(timespec="seconds"),
                    }
                    pose["mean_mt"] = pose["sensors"]["mlx"]["mean_mt"]
                    pose["std_mt"] = pose["sensors"]["mlx"]["std_mt"]
                    pose["norm_mt"] = pose["sensors"]["mlx"]["norm_mt"]

                    data["poses"].append(pose)
                    recorded.append(pose)
                    save_map(path, data)
                    print(f"  saved: roll={roll:g}")

                # Distinguishability check
                if len(recorded) >= 2:
                    sigma = _sensor_noise(recorded + data["poses"][:100], sensors)
                    min_pair = float("inf")
                    for i, a in enumerate(recorded):
                        for b in recorded[i + 1:]:
                            d = _weighted_distance(
                                _pose_means(a), _pose_means(b), sensors, sigma
                            )
                            min_pair = min(min_pair, d)
                    print(f"\n  distinguishability: min pairwise = {min_pair:.1f} σ")
                    if min_pair < 10.0:
                        print("  warning: roll is barely detectable here — skip this (yaw, pitch) or accept noisy roll")
    return 0


def cmd_anchor(args: argparse.Namespace) -> int:
    """Record 4 pitch anchors (0/90/180/270) per yaw for recalibration.

    For each yaw, user places the ball at the 4 known physical pitches
    (using the visible equator / pencil meridian), the script records,
    and stores poses with ``source: "anchor"``. Used later by
    ``fix_pitch`` to rescale ``pitch_deg`` labels of the sweep bins.
    """
    path = Path(args.file)
    data = load_map(path) if path.exists() else _new_file()
    pitch_angles = [0.0, 90.0, 180.0, 270.0]

    with SpatialClient(args.socket) as client:
        client.wait_ready()
        while True:
            print("\n=== anchor recording ===")
            yaw = _ask_float("  yaw (deg, empty to finish): ")
            if yaw is None:
                break

            anchor_id = f"anchors_yaw{yaw:g}"
            existing = [
                p for p in data["poses"]
                if p.get("source") == "anchor" and p.get("sweep_id") == anchor_id
            ]
            if existing:
                print(f"  {len(existing)} anchors already exist for yaw={yaw:g}")
                if input("  re-record? (y/n): ").strip().lower() != "y":
                    continue

            for pitch in pitch_angles:
                print(f"\n  place ball at yaw={yaw:g}, pitch={pitch:g}, roll=0")
                print("  (align equator for pitch=0, pencil meridian for 90/270)")
                input("  press Enter when ready... ")
                print(f"  recording {args.samples} samples...")
                try:
                    means, stds, n, rate = collect(client, args.samples, args.settle)
                except KeyboardInterrupt:
                    print("  anchor skipped")
                    continue

                pose = {
                    "index": len(data["poses"]) + 1,
                    "yaw_deg": yaw,
                    "pitch_deg": pitch,
                    "roll_deg": 0.0,
                    "n": n,
                    "rate_hz": round(rate, 2),
                    "source": "anchor",
                    "sweep_id": anchor_id,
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
                pose["mean_mt"] = pose["sensors"]["mlx"]["mean_mt"]
                pose["std_mt"] = pose["sensors"]["mlx"]["std_mt"]
                pose["norm_mt"] = pose["sensors"]["mlx"]["norm_mt"]

                data["poses"].append(pose)
                save_map(path, data)
                print(
                    f"  saved: tle={_fmt(means['tle'])} "
                    f"mlx={_fmt(means['mlx'])}"
                )

            print(f"\n  yaw={yaw:g} done ({len(pitch_angles)} anchors)")
    return 0

def cmd_fix_pitch(args: argparse.Namespace) -> int:
    """Rescale sweep ``pitch_deg`` labels using anchors.

    For each yaw that has both a sweep row and 4 anchors (0/90/180/270),
    each anchor is matched to the sweep bin with the closest field.
    Then every sweep bin gets a new ``pitch_deg`` = linear interpolation
    between anchor true angles based on bin index.
    """
    path = Path(args.file)
    data = load_map(path)
    sensors = _resolve_sensors(args.sensors, data["poses"])
    sigma = _sensor_noise(data["poses"], sensors)

    sweeps_by_yaw: dict[float, list[dict]] = {}
    for p in data["poses"]:
        if p.get("source") == "sweep":
            sweeps_by_yaw.setdefault(round(p["yaw_deg"], 2), []).append(p)

    anchors_by_yaw: dict[float, list[dict]] = {}
    for p in data["poses"]:
        if p.get("source") == "anchor":
            anchors_by_yaw.setdefault(round(p["yaw_deg"], 2), []).append(p)

    shared = sorted(set(sweeps_by_yaw) & set(anchors_by_yaw))
    print(f"recalibrating {len(shared)} yaw groups")

    total_changes = 0
    for yaw in shared:
        sweep = sorted(sweeps_by_yaw[yaw], key=lambda p: p["pitch_deg"])
        anchors = sorted(anchors_by_yaw[yaw], key=lambda p: p["pitch_deg"])
        N = len(sweep)

        if len(anchors) != 4:
            print(f"  yaw={yaw:g}: need 4 anchors, got {len(anchors)}, skip")
            continue

        anchor_to_bin: dict[float, int] = {}
        for anc in anchors:
            anc_field = _pose_means(anc)
            best_d = float("inf")
            best_i = -1
            for i, sp in enumerate(sweep):
                d = _weighted_distance(anc_field, _pose_means(sp), sensors, sigma)
                if d < best_d:
                    best_d = d
                    best_i = i
            anchor_to_bin[anc["pitch_deg"]] = best_i
            print(
                f"  yaw={yaw:g}: anchor {anc['pitch_deg']:g} -> bin {best_i} "
                f"(old label {sweep[best_i]['pitch_deg']:.1f}, d={best_d:.2f})"
            )

        b0 = anchor_to_bin.get(0.0, -1)
        b90 = anchor_to_bin.get(90.0, -1)
        b180 = anchor_to_bin.get(180.0, -1)
        b270 = anchor_to_bin.get(270.0, -1)

        if min(b90, b180, b270) < 0:
            print(f"  yaw={yaw:g}: missing anchors 90/180/270, skip")
            continue
        if not (b90 < b180 < b270):
            print(
                f"  yaw={yaw:g}: non-monotonic 90/180/270 "
                f"({b90}, {b180}, {b270}), skip"
            )
            continue

        # Build anchor sequence. Anchor-0 near start or near end?
        if b0 == -1 or b90 <= b0 <= b270:
            # no anchor-0 or weird; use boundaries
            seq = [
                (0, 0.0),
                (b90, 90.0),
                (b180, 180.0),
                (b270, 270.0),
                (N - 1, 360.0),
            ]
        elif b0 < b90:
            seq = [
                (b0, 0.0),
                (b90, 90.0),
                (b180, 180.0),
                (b270, 270.0),
                (N - 1, 360.0),
            ]
        else:  # b0 > b270 → anchor-0 is near the end (=360)
            seq = [
                (0, 0.0),
                (b90, 90.0),
                (b180, 180.0),
                (b270, 270.0),
                (b0, 360.0),
            ]

        for bin_i, sp in enumerate(sweep):
            true_angle = None
            for j in range(len(seq) - 1):
                bi, ai = seq[j]
                bj, aj = seq[j + 1]
                if bi <= bin_i <= bj:
                    true_angle = ai if bj == bi else ai + (aj - ai) * (bin_i - bi) / (bj - bi)
                    break
            if true_angle is None:
                true_angle = 0.0 if bin_i < seq[0][0] else 360.0
            old = sp["pitch_deg"]
            sp["pitch_deg"] = round(true_angle, 2)
            if abs(true_angle - old) > 0.01:
                total_changes += 1

    if total_changes == 0:
        print("no changes made")
        return 0
    save_map(path, data)
    print(f"\nrescaled {total_changes} pitch labels")
    print("run `evaluate` again to see the effect")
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

    print(f"{len(poses)} poses, leave-one-out nearest neighbour using {labels}")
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

    sweep = sub.add_parser(
        "sweep", help="record a continuous pitch sweep as a row of the map"
    )
    sweep.add_argument("file", nargs="?", default=DEFAULT_FILE)
    sweep.add_argument(
        "--yaw",
        type=float,
        required=True,
        help="fixed yaw for this sweep, degrees",
    )
    sweep.add_argument(
        "--axis",
        choices=("pitch", "roll"),
        default="pitch",
        help="axis to sweep around (default: pitch)",
    )
    sweep.add_argument(
        "--pitch",
        type=float,
        default=0.0,
        help="fixed pitch when --axis roll (default: 0)",
    )
    sweep.add_argument(
        "--arc-start",
        type=float,
        default=None,
        help="arc mode: roll start angle, degrees (use with --arc-end)",
    )
    sweep.add_argument(
        "--arc-end",
        type=float,
        default=None,
        help="arc mode: roll end angle, degrees (use with --arc-start)",
    )
    sweep.add_argument(
        "--bins",
        type=_positive_int,
        default=120,
        help="number of pitch bins (default: 120; ~3 deg/bin at 360 deg)",
    )
    sweep.add_argument(
        "--settle",
        type=float,
        default=1.5,
        help="settle time at start position, seconds (default: 1.5)",
    )
 
    sweep.add_argument(
        "--max-duration",
        type=float,
        default=60.0,
        help="maximum sweep duration, seconds (default: 60.0)",
    )
    _add_socket(sweep)
    sweep.set_defaults(func=cmd_sweep)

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

    anchor = sub.add_parser(
        "anchor", help="record 4 pitch anchors (0/90/180/270) per yaw"
    )
    anchor.add_argument("file", nargs="?", default=DEFAULT_FILE)
    anchor.add_argument("--samples", type=int, default=200)
    anchor.add_argument("--settle", type=float, default=1.0)
    _add_socket(anchor)
    anchor.set_defaults(func=cmd_anchor)

    fix_pitch = sub.add_parser(
        "fix_pitch", help="rescale sweep pitch labels using anchors"
    )
    fix_pitch.add_argument("file", nargs="?", default=DEFAULT_FILE)
    _add_sensors(fix_pitch)
    fix_pitch.set_defaults(func=cmd_fix_pitch)

    roll_sample = sub.add_parser(
        "roll_sample", help="record 4 roll samples per (yaw, pitch) grid point"
    )
    roll_sample.add_argument("file", nargs="?", default=DEFAULT_FILE)
    roll_sample.add_argument(
        "--yaws",
        default="0,40,80,120,160,200,240,280,320",
        help="comma-separated yaw grid (default: every 40 deg)",
    )
    roll_sample.add_argument(
        "--pitches",
        default="0,90,180,270",
        help="comma-separated pitch grid (default: 0/90/180/270)",
    )
    roll_sample.add_argument(
        "--rolls",
        default="0,90,180,270",
        help="comma-separated roll values to sample (default: 0/90/180/270)",
    )
    roll_sample.add_argument("--samples", type=int, default=200)
    roll_sample.add_argument("--settle", type=float, default=1.0)
    roll_sample.add_argument(
        "--force", action="store_true", help="overwrite existing roll samples"
    )
    _add_socket(roll_sample)
    roll_sample.set_defaults(func=cmd_roll_sample)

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