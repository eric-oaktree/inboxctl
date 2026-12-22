//! Persistence for the main window's and the satellite windows' last
//! on-screen geometry.
//!
//! The file is deliberately separate from user configuration: moving or
//! resizing a window is application state, not a setting the user should have
//! to maintain. Writes replace the file atomically so an interrupted shutdown
//! cannot leave a partially written state behind.

use std::error::Error;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::shared::config_file;
use crate::shared::dirs::app_config_dir;

/// Logical points, not pixels: the desktop's global coordinate space is
/// scale-independent, so a window saved on a Retina screen reopens on the
/// same screen even when another display with a different scale factor is
/// the primary one.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct WindowGeometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl WindowGeometry {
    fn validate(self) -> Result<Self, Box<dyn Error>> {
        let values = [self.x, self.y, self.width, self.height];
        if values.iter().any(|value| !value.is_finite()) {
            return Err("saved window geometry must be finite".into());
        }
        if self.width <= 0.0 || self.height <= 0.0 {
            return Err("saved window dimensions must be positive".into());
        }
        Ok(self)
    }
}

pub(super) fn load_default() -> Result<Option<WindowGeometry>, Box<dyn Error>> {
    load(&state_path()?)
}

pub(super) fn save_default(geometry: WindowGeometry) -> Result<(), Box<dyn Error>> {
    save(&state_path()?, geometry)
}

/// A satellite window's own geometry, filed under a key of its own so the
/// Help window and a composer each reopen the size they were left at. All
/// the windows of one kind share the key: the last closed one wins.
pub(super) fn load_aux(key: &str) -> Result<Option<WindowGeometry>, Box<dyn Error>> {
    load(&aux_path(key)?)
}

pub(super) fn save_aux(key: &str, geometry: WindowGeometry) -> Result<(), Box<dyn Error>> {
    save(&aux_path(key)?, geometry)
}

fn state_path() -> Result<PathBuf, Box<dyn Error>> {
    Ok(app_config_dir()?.join("window.toml"))
}

fn aux_path(key: &str) -> Result<PathBuf, Box<dyn Error>> {
    Ok(app_config_dir()?.join(format!("{key}-window.toml")))
}

fn load(path: &Path) -> Result<Option<WindowGeometry>, Box<dyn Error>> {
    match config_file::load_toml::<WindowGeometry>(path)? {
        Some(geometry) => Ok(Some(geometry.validate()?)),
        None => Ok(None),
    }
}

fn save(path: &Path, geometry: WindowGeometry) -> Result<(), Box<dyn Error>> {
    config_file::save_toml(path, &geometry.validate()?)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn geometry_round_trips_through_toml() {
        let expected = WindowGeometry {
            x: -640.0,
            y: 120.5,
            width: 1600.0,
            height: 1000.0,
        };
        let encoded = toml::to_string(&expected).expect("geometry should encode");
        let decoded = toml::from_str::<WindowGeometry>(&encoded)
            .expect("geometry should decode")
            .validate()
            .expect("geometry should validate");
        assert_eq!(decoded, expected);
    }

    #[test]
    fn saved_geometry_comes_back_from_its_own_file() {
        let dir = std::env::temp_dir()
            .join(format!("inboxctl-window-state-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("test directory should be creatable");
        let compose = dir.join("compose-window.toml");
        let help = dir.join("help-window.toml");
        let geometry = WindowGeometry {
            x: 40.0,
            y: 60.0,
            width: 900.0,
            height: 720.0,
        };
        save(&compose, geometry).expect("geometry should save");
        assert_eq!(load(&compose).expect("saved file should load"), Some(geometry));
        // A second window's key is a file of its own, so one size does not
        // stand in for another's.
        assert_eq!(load(&help).expect("an absent file is not an error"), None);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn zero_sized_geometry_is_rejected() {
        let geometry = WindowGeometry {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 800.0,
        };
        assert!(geometry.validate().is_err());
    }

    #[test]
    fn pre_logical_integer_state_still_decodes() {
        let decoded = toml::from_str::<WindowGeometry>("x = -640\ny = 120\nwidth = 1600\nheight = 1000\n")
            .expect("integer fields should decode into points")
            .validate()
            .expect("decoded geometry should validate");
        assert_eq!(
            decoded,
            WindowGeometry {
                x: -640.0,
                y: 120.0,
                width: 1600.0,
                height: 1000.0,
            }
        );
    }
}
