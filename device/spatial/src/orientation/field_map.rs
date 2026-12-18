//! Magnetic-field map pose recovery.
//!
//! This is the firmware-side port of `blender/scripts/demo_2dof.py`: it finds
//! the nearest recorded poses in noise-whitened field space and turns the
//! nearest neighbours into a smooth yaw/pitch estimate using hysteresis,
//! local interpolation and an exponential moving average.

use libm::sqrtf;

include!(concat!(env!("OUT_DIR"), "/field_map_data.rs"));

pub const SENSOR_TLE: u8 = 1;
pub const SENSOR_MLX: u8 = 2;
const SENSOR_BOTH: u8 = SENSOR_TLE | SENSOR_MLX;

/// Tuning parameters from `demo_2dof.py`.
pub const HYSTERESIS_WEIGHT: f32 = 10.0;
pub const TOP_K: usize = 6;
pub const SMOOTH: f32 = 0.7;
pub const INTERPOLATE: bool = true;

/// Divisor applied to yaw/pitch hysteresis penalties (degrees).
const HYSTERESIS_YAW_SCALE: f32 = 20.0;
const HYSTERESIS_PITCH_SCALE: f32 = 3.0;

/// Interpolation accepts candidates within this angle of the winner.
const INTERPOLATION_ANGLE_LIMIT: f32 = 30.0;
/// ...and within this multiple of the winner's field distance.
const INTERPOLATION_DISTANCE_RATIO: f32 = 3.0;
const INTERPOLATION_DISTANCE_EPSILON: f32 = 1e-6;

const NO_NODE: u16 = u16::MAX;
const POSE_MASK: u16 = 0x1FFF;
const AXIS_SHIFT: u32 = 13;

#[derive(Clone, Copy)]
pub struct MapPose {
    /// `[tle_x, tle_y, tle_z, mlx_x, mlx_y, mlx_z]` in mT.
    field_mt: [f32; 6],
    yaw_deg: f32,
    pitch_deg: f32,
}

#[derive(Clone, Copy)]
pub struct KdNode {
    /// Low 13 bits hold the pose index, high 3 bits hold the split axis.
    pose_axis: u16,
    left: u16,
    right: u16,
}

#[derive(Clone, Copy)]
struct TopCandidate {
    pose: u16,
    dist_sq: f32,
}

#[derive(Clone, Copy)]
pub struct PoseEstimate {
    pub yaw_deg: f32,
    pub pitch_deg: f32,
}

pub fn angle_diff_deg(a: f32, b: f32) -> f32 {
    let diff = (a - b + 180.0) % 360.0;
    (if diff < 0.0 { diff + 360.0 } else { diff }) - 180.0
}

fn is_better(dist_sq: f32, pose: u16, other_dist_sq: f32, other_pose: u16) -> bool {
    dist_sq < other_dist_sq || (dist_sq == other_dist_sq && pose < other_pose)
}

fn distance_sq(query: &[f32; 6], pose: &MapPose, sensors: u8) -> f32 {
    let mut total = 0.0_f32;
    if sensors & SENSOR_TLE != 0 {
        for axis in 0..3 {
            let diff = (query[axis] - pose.field_mt[axis]) * FIELD_INV_SIGMA[axis];
            total += diff * diff;
        }
    }
    if sensors & SENSOR_MLX != 0 {
        for axis in 3..6 {
            let diff = (query[axis] - pose.field_mt[axis]) * FIELD_INV_SIGMA[axis];
            total += diff * diff;
        }
    }
    total
}

struct Search<'a> {
    query: &'a [f32; 6],
    sensors: u8,
    tree: &'a [KdNode],
    best: [TopCandidate; TOP_K],
    count: usize,
}

impl Search<'_> {
    fn insert(&mut self, pose: u16, dist_sq: f32) {
        let mut position;
        if self.count < TOP_K {
            position = self.count;
            self.count += 1;
        } else {
            let last = self.best[TOP_K - 1];
            if !is_better(dist_sq, pose, last.dist_sq, last.pose) {
                return;
            }
            position = TOP_K - 1;
        }

        while position > 0 {
            let previous = self.best[position - 1];
            if !is_better(dist_sq, pose, previous.dist_sq, previous.pose) {
                break;
            }
            self.best[position] = previous;
            position -= 1;
        }
        self.best[position] = TopCandidate { pose, dist_sq };
    }

    fn search_node(&mut self, node_index: u16) {
        if node_index == NO_NODE {
            return;
        }

        let node = self.tree[node_index as usize];
        let pose_index = node.pose_axis & POSE_MASK;
        let pose = POSES[pose_index as usize];
        let dist_sq = distance_sq(self.query, &pose, self.sensors);
        self.insert(pose_index, dist_sq);

        let axis = (node.pose_axis >> AXIS_SHIFT) as usize;
        let sensor = if axis < 3 { SENSOR_TLE } else { SENSOR_MLX };
        let diff = (self.query[axis] - pose.field_mt[axis]) * FIELD_INV_SIGMA[axis];
        let plane_sq = if self.sensors & sensor != 0 {
            diff * diff
        } else {
            0.0
        };

        let (near, far) = if self.query[axis] < pose.field_mt[axis] {
            (node.left, node.right)
        } else {
            (node.right, node.left)
        };
        self.search_node(near);

        let limit = if self.count == TOP_K {
            self.best[TOP_K - 1].dist_sq
        } else {
            f32::INFINITY
        };
        if plane_sq <= limit {
            self.search_node(far);
        }
    }
}

pub struct Tracker {
    previous: Option<(f32, f32)>,
}

impl Tracker {
    pub const fn new() -> Self {
        Self { previous: None }
    }

    pub fn reset(&mut self) {
        self.previous = None;
    }

    /// Recover `(yaw, pitch)` from the fields of whichever sensors are available.
    pub fn update(&mut self, tle: Option<[f32; 3]>, mlx: Option<[f32; 3]>) -> Option<PoseEstimate> {
        let mut query = [0.0_f32; 6];
        let mut sensors = 0_u8;
        if let Some(field) = tle {
            query[..3].copy_from_slice(&field);
            sensors |= SENSOR_TLE;
        }
        if let Some(field) = mlx {
            query[3..].copy_from_slice(&field);
            sensors |= SENSOR_MLX;
        }

        let (tree, root) = match sensors {
            SENSOR_TLE => (&KD_TLE_NODES[..], KD_TLE_ROOT),
            SENSOR_MLX => (&KD_MLX_NODES[..], KD_MLX_ROOT),
            SENSOR_BOTH => (&KD_BOTH_NODES[..], KD_BOTH_ROOT),
            _ => return None,
        };

        let mut search = Search {
            query: &query,
            sensors,
            tree,
            best: [TopCandidate {
                pose: 0,
                dist_sq: 0.0,
            }; TOP_K],
            count: 0,
        };
        search.search_node(root);
        if search.count == 0 {
            return None;
        }

        let mut candidate_poses = [0_u16; TOP_K];
        let mut candidate_dists = [0.0_f32; TOP_K];
        for index in 0..search.count {
            candidate_poses[index] = search.best[index].pose;
            candidate_dists[index] = sqrtf(search.best[index].dist_sq);
        }

        let winner_index = if let Some((prev_yaw, prev_pitch)) = self.previous {
            let mut best: Option<(f32, usize)> = None;
            for (index, &pose_index) in candidate_poses[..search.count].iter().enumerate() {
                let pose = POSES[pose_index as usize];
                let dy = angle_diff_deg(pose.yaw_deg, prev_yaw).abs();
                let dp = angle_diff_deg(pose.pitch_deg, prev_pitch).abs();
                let score = candidate_dists[index]
                    + HYSTERESIS_WEIGHT * (dy / HYSTERESIS_YAW_SCALE + dp / HYSTERESIS_PITCH_SCALE);
                if best.is_none_or(|(best_score, _)| score < best_score) {
                    best = Some((score, index));
                }
            }
            best.map_or(0, |(_, index)| index)
        } else {
            0
        };

        let winner_pose = POSES[candidate_poses[winner_index] as usize];
        let winner_dist = candidate_dists[winner_index];
        let mut yaw = winner_pose.yaw_deg;
        let mut pitch = winner_pose.pitch_deg;

        if INTERPOLATE {
            let mut close_poses = [0_u16; TOP_K];
            let mut close_dists = [0.0_f32; TOP_K];
            close_poses[0] = candidate_poses[winner_index];
            close_dists[0] = winner_dist;
            let mut close_count = 1_usize;
            for (index, &pose_index) in candidate_poses[..search.count].iter().enumerate() {
                if index == winner_index {
                    continue;
                }
                let pose = POSES[pose_index as usize];
                let dist = candidate_dists[index];
                if angle_diff_deg(pose.yaw_deg, winner_pose.yaw_deg).abs()
                    < INTERPOLATION_ANGLE_LIMIT
                    && angle_diff_deg(pose.pitch_deg, winner_pose.pitch_deg).abs()
                        < INTERPOLATION_ANGLE_LIMIT
                    && dist < winner_dist * INTERPOLATION_DISTANCE_RATIO
                {
                    close_poses[close_count] = pose_index;
                    close_dists[close_count] = dist;
                    close_count += 1;
                }
            }

            if close_count >= 2 {
                let mut total_weight = 0.0_f32;
                let mut yaw_offset = 0.0_f32;
                let mut pitch_offset = 0.0_f32;
                for index in 0..close_count {
                    let pose = POSES[close_poses[index] as usize];
                    let weight = 1.0 / (close_dists[index] + INTERPOLATION_DISTANCE_EPSILON);
                    total_weight += weight;
                    yaw_offset += weight * angle_diff_deg(pose.yaw_deg, winner_pose.yaw_deg);
                    pitch_offset += weight * angle_diff_deg(pose.pitch_deg, winner_pose.pitch_deg);
                }
                yaw = winner_pose.yaw_deg + yaw_offset / total_weight;
                pitch = winner_pose.pitch_deg + pitch_offset / total_weight;
            }
        }

        if let Some((prev_yaw, prev_pitch)) = self.previous {
            if SMOOTH < 1.0 {
                yaw = prev_yaw + SMOOTH * angle_diff_deg(yaw, prev_yaw);
                pitch = prev_pitch + SMOOTH * angle_diff_deg(pitch, prev_pitch);
            }
        }
        self.previous = Some((yaw, pitch));

        Some(PoseEstimate {
            yaw_deg: yaw,
            pitch_deg: pitch,
        })
    }
}
