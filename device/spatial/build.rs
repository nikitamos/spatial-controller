use std::{
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

const NO_NODE: u16 = u16::MAX;
const MAX_POSES: usize = 0x1FFF;
const AXIS_SHIFT: u32 = 13;
const SIGMA_FLOOR_MT: f64 = 1e-4;

#[derive(Clone, Copy)]
struct Pose {
    field_mt: [f64; 6],
    yaw_deg: f64,
    pitch_deg: f64,
}

#[derive(Clone, Copy)]
struct KdNode {
    pose: u16,
    axis: u8,
    left: u16,
    right: u16,
}

fn parse_vec3(value: Option<&Value>) -> Option<[f64; 3]> {
    let values = value?.as_array()?;
    if values.len() < 3 {
        return None;
    }
    Some([
        values[0].as_f64()?,
        values[1].as_f64()?,
        values[2].as_f64()?,
    ])
}

fn sensor_values(pose: &Value, sensor: &str, key: &str) -> Option<[f64; 3]> {
    if let Some(value) = pose.pointer(&format!("/sensors/{sensor}/{key}")) {
        return parse_vec3(Some(value));
    }
    // Legacy maps stored the MLX90393 mean/std at the top level.
    if sensor == "mlx" {
        parse_vec3(pose.get(key))
    } else {
        None
    }
}

fn axis_sigma(std_axes: &[[Option<f64>; 6]], axis: usize) -> f64 {
    let mut values: Vec<f64> = std_axes
        .iter()
        .filter_map(|pose| pose[axis])
        .filter(|value| value.is_finite() && *value > 0.0)
        .collect();
    if values.is_empty() {
        0.01
    } else {
        values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        values[values.len() / 2].max(SIGMA_FLOOR_MT)
    }
}

fn build_tree(poses: &[Pose], axes: &[u8], inv_sigma: &[f64; 6]) -> (Vec<KdNode>, u16) {
    fn rec(
        poses: &[Pose],
        indices: &mut [usize],
        axes: &[u8],
        inv_sigma: &[f64; 6],
        nodes: &mut Vec<KdNode>,
    ) -> u16 {
        if indices.is_empty() {
            return NO_NODE;
        }

        let mut split_axis = axes[0];
        let mut best_spread = -1.0_f64;
        for &axis in axes {
            let axis_index = axis as usize;
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            for &index in indices.iter() {
                let value = poses[index].field_mt[axis_index] * inv_sigma[axis_index];
                min = min.min(value);
                max = max.max(value);
            }
            let spread = max - min;
            if spread > best_spread {
                best_spread = spread;
                split_axis = axis;
            }
        }

        let axis_index = split_axis as usize;
        indices.sort_by(|&a, &b| {
            poses[a].field_mt[axis_index]
                .partial_cmp(&poses[b].field_mt[axis_index])
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.cmp(&b))
        });

        let mid = indices.len() / 2;
        let pose = indices[mid] as u16;
        let node_index = nodes.len() as u16;
        nodes.push(KdNode {
            pose,
            axis: split_axis,
            left: NO_NODE,
            right: NO_NODE,
        });

        let (left_indices, rest) = indices.split_at_mut(mid);
        let right_indices = &mut rest[1..];
        let left = rec(poses, left_indices, axes, inv_sigma, nodes);
        let right = rec(poses, right_indices, axes, inv_sigma, nodes);
        nodes[node_index as usize].left = left;
        nodes[node_index as usize].right = right;
        node_index
    }

    let mut indices: Vec<usize> = (0..poses.len()).collect();
    let mut nodes = Vec::with_capacity(poses.len());
    let root = rec(poses, &mut indices, axes, inv_sigma, &mut nodes);
    (nodes, root)
}

fn f32_lit(value: f64) -> String {
    let value = value as f32;
    if value.is_nan() {
        "f32::NAN".to_owned()
    } else if value == f32::INFINITY {
        "f32::INFINITY".to_owned()
    } else if value == f32::NEG_INFINITY {
        "f32::NEG_INFINITY".to_owned()
    } else {
        format!("{value:?}")
    }
}

fn emit_tree(out: &mut String, name: &str, nodes: &[KdNode], root: u16) {
    writeln!(out, "pub const {name}_ROOT: u16 = {root};").unwrap();
    writeln!(out, "pub static {name}_NODES: [KdNode; POSE_COUNT] = [").unwrap();
    for node in nodes {
        writeln!(
            out,
            "    KdNode {{ pose_axis: {}, left: {}, right: {} }},",
            u32::from(node.pose) | (u32::from(node.axis) << AXIS_SHIFT),
            node.left,
            node.right
        )
        .unwrap();
    }
    writeln!(out, "];").unwrap();
}

fn main() {
    println!("cargo:rustc-link-arg-bins=--nmagic");
    println!("cargo:rustc-link-arg-bins=-Tlink.x");
    println!("cargo:rustc-link-arg-bins=-Tdefmt.x");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let map_path = manifest_dir.join("../../blender/field_map.json");
    println!("cargo:rerun-if-changed={}", map_path.display());

    let text = fs::read_to_string(&map_path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", map_path.display()));
    let root: Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("failed to parse {}: {error}", map_path.display()));
    let raw_poses = root
        .get("poses")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("{} has no poses array", map_path.display()));

    let mut poses = Vec::new();
    let mut std_axes = Vec::new();
    for (index, pose) in raw_poses.iter().enumerate() {
        if pose.get("source").and_then(Value::as_str) == Some("anchor") {
            continue;
        }
        let yaw_deg = pose
            .get("yaw_deg")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| panic!("pose #{index} has no yaw_deg"));
        let pitch_deg = pose
            .get("pitch_deg")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| panic!("pose #{index} has no pitch_deg"));

        let tle = sensor_values(pose, "tle", "mean_mt")
            .unwrap_or_else(|| panic!("pose #{index} has no TLE mean_mt"));
        let mlx = sensor_values(pose, "mlx", "mean_mt")
            .unwrap_or_else(|| panic!("pose #{index} has no MLX mean_mt"));
        let tle_std = sensor_values(pose, "tle", "std_mt");
        let mlx_std = sensor_values(pose, "mlx", "std_mt");

        poses.push(Pose {
            field_mt: [tle[0], tle[1], tle[2], mlx[0], mlx[1], mlx[2]],
            yaw_deg,
            pitch_deg,
        });
        let mut stds = [None; 6];
        if let Some(std) = tle_std {
            stds[..3].copy_from_slice(&std.map(Some));
        }
        if let Some(std) = mlx_std {
            stds[3..].copy_from_slice(&std.map(Some));
        }
        std_axes.push(stds);
    }

    assert!(
        !poses.is_empty(),
        "{} contains no non-anchor poses",
        map_path.display()
    );
    assert!(
        poses.len() <= MAX_POSES,
        "field map has too many poses for packed kd-tree nodes"
    );

    let sigmas_f64: [f64; 6] = std::array::from_fn(|axis| axis_sigma(&std_axes, axis));
    let inv_sigma: [f64; 6] = std::array::from_fn(|axis| 1.0 / sigmas_f64[axis]);
    let inv_sigma_f32: [f32; 6] = sigmas_f64.map(|value| (1.0 / value) as f32);

    let (both_nodes, both_root) = build_tree(&poses, &[0, 1, 2, 3, 4, 5], &inv_sigma);
    let (tle_nodes, tle_root) = build_tree(&poses, &[0, 1, 2], &inv_sigma);
    let (mlx_nodes, mlx_root) = build_tree(&poses, &[3, 4, 5], &inv_sigma);

    let mut out = String::new();
    writeln!(
        out,
        "// @generated by device/spatial/build.rs from blender/field_map.json; do not edit."
    )
    .unwrap();
    writeln!(out, "pub const POSE_COUNT: usize = {};", poses.len()).unwrap();
    writeln!(
        out,
        "pub const FIELD_INV_SIGMA: [f32; 6] = [{}, {}, {}, {}, {}, {}];",
        f32_lit(inv_sigma_f32[0] as f64),
        f32_lit(inv_sigma_f32[1] as f64),
        f32_lit(inv_sigma_f32[2] as f64),
        f32_lit(inv_sigma_f32[3] as f64),
        f32_lit(inv_sigma_f32[4] as f64),
        f32_lit(inv_sigma_f32[5] as f64),
    )
    .unwrap();
    writeln!(out, "pub static POSES: [MapPose; POSE_COUNT] = [").unwrap();
    for pose in &poses {
        writeln!(
            out,
            "    MapPose {{ field_mt: [{}, {}, {}, {}, {}, {}], yaw_deg: {}, pitch_deg: {} }},",
            f32_lit(pose.field_mt[0]),
            f32_lit(pose.field_mt[1]),
            f32_lit(pose.field_mt[2]),
            f32_lit(pose.field_mt[3]),
            f32_lit(pose.field_mt[4]),
            f32_lit(pose.field_mt[5]),
            f32_lit(pose.yaw_deg),
            f32_lit(pose.pitch_deg),
        )
        .unwrap();
    }
    writeln!(out, "];").unwrap();

    emit_tree(&mut out, "KD_BOTH", &both_nodes, both_root);
    emit_tree(&mut out, "KD_TLE", &tle_nodes, tle_root);
    emit_tree(&mut out, "KD_MLX", &mlx_nodes, mlx_root);

    let out_path = Path::new(&env::var("OUT_DIR").unwrap()).join("field_map_data.rs");
    fs::write(&out_path, out)
        .unwrap_or_else(|error| panic!("failed to write {}: {error}", out_path.display()));
}
