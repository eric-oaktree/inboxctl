//! The installation identifier: a random value generated on the first start
//! and kept in the cache directory from then on. It keys the on-disk
//! credential cache the program keeps beside it, so a cache copied to
//! another machine — or one whose identifier the user deleted — holds nothing
//! readable.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// File under the cache directory holding the identifier.
const ID_FILE: &str = "installation-id";

/// Identifier length in hex characters (128 bits).
const ID_LEN: usize = 32;

/// `$XDG_CACHE_HOME/<program>`, falling back to `~/.cache/<program>`. Created if
/// missing.
pub fn cache_dir() -> io::Result<PathBuf> {
    let base = match std::env::var_os("XDG_CACHE_HOME") {
        Some(xdg) if !xdg.is_empty() => PathBuf::from(xdg),
        _ => dirs::home_dir()
            .ok_or_else(|| io::Error::other("cannot determine home directory"))?
            .join(".cache"),
    };
    let dir = base.join(super::APP_NAME);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// This installation's identifier, read from the cache directory or generated
/// and written there on the first call. `None` when the cache directory is
/// unreachable; callers then run without on-disk credential caching.
pub fn id() -> Option<&'static str> {
    static ID: OnceLock<Option<String>> = OnceLock::new();
    ID.get_or_init(|| match cache_dir().and_then(|dir| id_in(&dir)) {
        Ok(id) => Some(id),
        Err(err) => {
            eprintln!("inboxctl: no installation identifier ({err}); credentials stay uncached");
            None
        }
    })
    .as_deref()
}

/// Reads `<dir>/installation-id`, generating and storing a fresh identifier
/// when the file is absent or its contents are not an identifier.
pub fn id_in(dir: &Path) -> io::Result<String> {
    let path = dir.join(ID_FILE);
    if let Ok(existing) = fs::read_to_string(&path) {
        let existing = existing.trim();
        if is_well_formed(existing) {
            return Ok(existing.to_string());
        }
    }
    fs::create_dir_all(dir)?;
    let fresh = generate();
    write_private(&path, fresh.as_bytes())?;
    Ok(fresh)
}

fn is_well_formed(candidate: &str) -> bool {
    candidate.len() == ID_LEN && candidate.bytes().all(|b| b.is_ascii_hexdigit())
}

fn generate() -> String {
    let mut id = String::with_capacity(ID_LEN);
    for _ in 0..ID_LEN / 16 {
        id.push_str(&format!("{:016x}", random_u64()));
    }
    id
}

/// A random 64-bit value. `RandomState` seeds each instance from the system,
/// which is the entropy source the standard library exposes without a crate.
pub(crate) fn random_u64() -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_nanos() as u64)
            .unwrap_or(0),
    );
    hasher.write_u32(std::process::id());
    hasher.finish()
}

/// Writes `bytes`, creating the file readable by its owner only — these files
/// hold the key to, and the ciphertext of, the account's password.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}

#[cfg(test)]
mod tests {
    use super::{generate, id_in, is_well_formed};

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("inboxctl-install-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn generated_identifiers_are_well_formed_and_distinct() {
        let first = generate();
        let second = generate();
        assert!(is_well_formed(&first), "not an identifier: {first}");
        assert_ne!(first, second);
    }

    #[test]
    fn the_identifier_survives_the_next_start() {
        let dir = temp_dir("stable");
        let first = id_in(&dir).expect("generate");
        let second = id_in(&dir).expect("read back");
        assert_eq!(first, second);
    }

    #[test]
    fn a_damaged_identifier_file_is_replaced() {
        let dir = temp_dir("damaged");
        std::fs::write(dir.join(super::ID_FILE), "not an identifier").expect("write");
        let id = id_in(&dir).expect("regenerate");
        assert!(is_well_formed(&id), "not an identifier: {id}");
        assert_eq!(id, id_in(&dir).expect("read back"));
    }
}
