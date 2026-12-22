//! Where the program keeps its files, by the XDG base directory rules:
//! configuration the reader edits, state the program writes for itself,
//! and the cache ([`super::installation::cache_dir`]). Every directory
//! is created on first ask.

use std::error::Error;
use std::fs;
use std::path::PathBuf;

const NO_HOME: &str = "cannot determine home directory";

/// `$XDG_CONFIG_HOME`, falling back to `~/.config`. Created if missing.
pub fn config_dir() -> Result<PathBuf, Box<dyn Error>> {
    let dir = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(xdg) if !xdg.is_empty() => PathBuf::from(xdg),
        _ => dirs::home_dir().ok_or(NO_HOME)?.join(".config"),
    };
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The program's own directory under [`config_dir`], named after it.
pub fn app_config_dir() -> Result<PathBuf, Box<dyn Error>> {
    let dir = config_dir()?.join(super::APP_NAME);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Where the program keeps what it wrote itself — the folder tree's
/// expansion and order — as opposed to what the reader wrote. These files
/// are rewritten whole on every change, so nothing hand-edited belongs in
/// them.
pub fn state_dir() -> Result<PathBuf, Box<dyn Error>> {
    let dir = match std::env::var_os("XDG_STATE_HOME") {
        Some(xdg) if !xdg.is_empty() => PathBuf::from(xdg),
        _ => dirs::home_dir().ok_or(NO_HOME)?.join(".local").join("state"),
    };
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The program's own directory under [`state_dir`], named after it.
pub fn app_state_dir() -> Result<PathBuf, Box<dyn Error>> {
    let dir = state_dir()?.join(super::APP_NAME);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}
