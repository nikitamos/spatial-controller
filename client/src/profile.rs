//! Host-side persistence of the device calibration profile.
//!
//! The profile is stored as a serialized [`CalibrationProfile`] protobuf at
//! `~/.config/spatial-controller/calibration.pb`.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use prost::Message;

use crate::grpc::contracts::CalibrationProfile;

/// Directory, relative to `$HOME`, holding the daemon configuration.
pub const CONFIG_DIR: &str = ".config/spatial-controller";
/// File name of the stored calibration profile.
pub const PROFILE_FILE: &str = "calibration.pb";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Default path of the stored calibration profile.
pub fn default_profile_path() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .ok_or_else(|| "HOME is not set; cannot locate calibration profile".to_owned())?;

    Ok(PathBuf::from(home).join(CONFIG_DIR).join(PROFILE_FILE))
}

/// Load a profile from `path`, returning `None` when the file does not exist.
pub fn load_profile_from(path: &Path) -> Result<Option<CalibrationProfile>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "failed to read calibration profile {}: {error}",
                path.display()
            ));
        }
    };

    CalibrationProfile::decode(bytes.as_slice())
        .map(Some)
        .map_err(|error| {
            format!(
                "failed to decode calibration profile {}: {error}",
                path.display()
            )
        })
}

/// Replace the profile at `path` with `profile`.
///
/// The encoded profile is written to a temporary file in the same directory
/// and renamed over the old file, so any previous profile is replaced and a
/// crash cannot leave a partially written profile behind.
pub fn store_profile_at(path: &Path, profile: &CalibrationProfile) -> Result<(), String> {
    let parent = path.parent().ok_or_else(|| {
        format!(
            "calibration profile path has no parent directory: {}",
            path.display()
        )
    })?;
    fs::create_dir_all(parent).map_err(|error| {
        format!(
            "failed to create calibration profile directory {}: {error}",
            parent.display()
        )
    })?;

    let bytes = profile.encode_to_vec();
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_path = path.with_extension(format!("pb.tmp.{}.{counter}", std::process::id()));

    if let Err(error) = fs::write(&temp_path, &bytes) {
        let _ = fs::remove_file(&temp_path);
        return Err(format!(
            "failed to write calibration profile {}: {error}",
            temp_path.display()
        ));
    }

    if let Err(error) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(format!(
            "failed to replace calibration profile {}: {error}",
            path.display()
        ));
    }

    Ok(())
}

/// Load the stored calibration profile, if there is one.
pub fn load_calibration_profile() -> Result<Option<CalibrationProfile>, String> {
    let path = default_profile_path()?;
    load_profile_from(&path)
}

/// Store (or replace) the calibration profile at the default location.
pub fn store_calibration_profile(profile: &CalibrationProfile) -> Result<(), String> {
    let path = default_profile_path()?;
    store_profile_at(&path, profile)
}
