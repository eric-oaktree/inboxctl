//! Passwords produced by a `password_command`, kept encrypted under the cache
//! directory so the command runs once per installation rather than once per
//! start — keychains and agents stop prompting on every launch.
//!
//! An entry is XOR-encrypted with a keystream derived from the installation
//! identifier ([`crate::installation`]), the command it came from, and a
//! per-entry nonce, and carries a tag over the same three. An entry read with
//! the wrong identifier, under a different command, or after any edit fails
//! the tag and is treated as absent — the command runs again.

use std::fs;
use std::hash::{DefaultHasher, Hasher};
use std::io;
use std::path::{Path, PathBuf};

/// Entry layout version; a bump invalidates entries rather than misreading
/// them.
const VERSION: u8 = 1;

/// Version byte, nonce, tag.
const HEADER_LEN: usize = 1 + 8 + 8;

/// How long a credential command may run. Long enough to answer a
/// keychain or 1Password prompt; a prompt nobody answers ends here.
const COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// The cached password for `command`, or `None` when there is no usable entry.
pub fn load(command: &str) -> Option<String> {
    load_from(&entries_dir().ok()?, crate::installation::id()?, command)
}

/// Stores `password` for `command`. Does nothing when this installation has no
/// identifier — there would be no key to read it back with.
pub fn save(command: &str, password: &str) -> io::Result<()> {
    let Some(id) = crate::installation::id() else {
        return Ok(());
    };
    save_in(&entries_dir()?, id, command, password)
}

/// Drops the entry for `command`, so the next call runs it again. An entry
/// that was never there is not a failure: the caller wanted it gone.
pub fn forget(command: &str) -> io::Result<()> {
    forget_in(&entries_dir()?, command)
}

pub fn forget_in(dir: &Path, command: &str) -> io::Result<()> {
    match fs::remove_file(dir.join(entry_name(command))) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// `<cache>/credentials`, one file per command.
fn entries_dir() -> io::Result<PathBuf> {
    Ok(crate::installation::cache_dir()?.join("credentials"))
}

pub fn load_from(dir: &Path, id: &str, command: &str) -> Option<String> {
    let bytes = fs::read(dir.join(entry_name(command))).ok()?;
    open(id, command, &bytes)
}

pub fn save_in(dir: &Path, id: &str, command: &str, password: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    crate::installation::write_private(&dir.join(entry_name(command)), &seal(id, command, password))
}

/// `text` encrypted under the installation identifier `id`, in the entry
/// layout this cache writes. `domain` keeps one use of the cipher from
/// reading another's: a password sealed for a command does not open as
/// anything else. It is the command for a cached password.
pub fn seal(id: &str, domain: &str, text: &str) -> Vec<u8> {
    let nonce = crate::installation::random_u64();
    let mut entry = Vec::with_capacity(HEADER_LEN + text.len());
    entry.push(VERSION);
    entry.extend_from_slice(&nonce.to_le_bytes());
    entry.extend_from_slice(&tag(id, nonce, domain, text.as_bytes()).to_le_bytes());
    entry.extend_from_slice(text.as_bytes());
    apply_keystream(id, nonce, &mut entry[HEADER_LEN..]);
    entry
}

/// What [`seal`] sealed, or `None` for bytes sealed under another
/// identifier or domain, or edited since.
pub fn open(id: &str, domain: &str, bytes: &[u8]) -> Option<String> {
    if bytes.len() < HEADER_LEN || bytes[0] != VERSION {
        return None;
    }
    let nonce = u64::from_le_bytes(bytes[1..9].try_into().ok()?);
    let stored_tag = u64::from_le_bytes(bytes[9..HEADER_LEN].try_into().ok()?);
    let mut plaintext = bytes[HEADER_LEN..].to_vec();
    apply_keystream(id, nonce, &mut plaintext);
    if tag(id, nonce, domain, &plaintext) != stored_tag {
        return None;
    }
    String::from_utf8(plaintext).ok()
}

/// File name for `command`: a stable digest, so the command line itself (which
/// can name a host or an account) doesn't become a file name.
fn entry_name(command: &str) -> String {
    let mut digest: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in command.as_bytes() {
        digest ^= u64::from(*byte);
        digest = digest.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{digest:016x}.cred")
}

fn apply_keystream(id: &str, nonce: u64, buf: &mut [u8]) {
    for (block, chunk) in buf.chunks_mut(8).enumerate() {
        let key = mix(id, nonce, b"stream", &(block as u64).to_le_bytes()).to_le_bytes();
        for (byte, k) in chunk.iter_mut().zip(key) {
            *byte ^= k;
        }
    }
}

fn tag(id: &str, nonce: u64, command: &str, plaintext: &[u8]) -> u64 {
    let mut material = Vec::with_capacity(command.len() + plaintext.len() + 8);
    material.extend_from_slice(&(command.len() as u64).to_le_bytes());
    material.extend_from_slice(command.as_bytes());
    material.extend_from_slice(plaintext);
    mix(id, nonce, b"tag", &material)
}

/// `DefaultHasher` is seeded identically in every process, so the keystream a
/// later start derives from the same identifier matches this one's.
fn mix(id: &str, nonce: u64, domain: &[u8], material: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    hasher.write(domain);
    hasher.write(id.as_bytes());
    hasher.write_u64(nonce);
    hasher.write(material);
    hasher.finish()
}

/// Runs `command` once per installation and hands back what it printed.
///
/// The first run is remembered twice over: sealed in memory for the rest
/// of this process, and encrypted into [`crate::settings::credential_cache`] for the
/// next one, so a keychain or an agent prompts once instead of on every
/// start. Both caches are keyed by the command itself.
pub fn cached_command_output(command: &str) -> std::io::Result<String> {
    static CACHE: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<String, crate::settings::secret::Sealed>>,
    > = std::sync::LazyLock::new(std::sync::Mutex::default);
    // The lock is held across the command run so concurrent callers of the
    // same command can't trigger a second prompt.
    let mut cache = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(sealed) = cache.get(command) {
        return Ok(sealed.reveal());
    }
    if let Some(secret) = crate::settings::credential_cache::load(command) {
        cache.insert(command.to_string(), crate::settings::secret::Sealed::seal(&secret));
        return Ok(secret);
    }
    let secret = run_command(command)?;
    if let Err(err) = crate::settings::credential_cache::save(command, &secret) {
        eprintln!("{}", crate::labels::accounts::could_not_store_credential(&err));
    }
    cache.insert(command.to_string(), crate::settings::secret::Sealed::seal(&secret));
    Ok(secret)
}

/// Shells out for a credential; use [`cached_command_output`], which
/// caches, unless the answer is one that must not be cached.
pub fn run_command(command: &str) -> std::io::Result<String> {
    let output = match crate::command::spawn_credential(command)?.output_within(COMMAND_TIMEOUT) {
        Ok(output) => output,
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                crate::labels::accounts::credential_command_timed_out(command, COMMAND_TIMEOUT.as_secs()),
            ));
        }
        Err(error) => return Err(error),
    };
    if !output.status.success() {
        // The command's own diagnosis ("1Password CLI couldn't connect to the
        // desktop app") is the actionable part; an exit status alone leaves
        // the user guessing which half of the setup broke.
        let reason = String::from_utf8_lossy(&output.stderr);
        let reason = reason.lines().find(|line| !line.trim().is_empty()).unwrap_or_default();
        return Err(std::io::Error::other(match reason {
            "" => crate::labels::accounts::credential_command_exited_with(command, output.status),
            reason => {
                crate::labels::accounts::credential_command_exited_with_2(command, output.status, reason)
            }
        }));
    }
    Ok(String::from_utf8(output.stdout)
        .map_err(std::io::Error::other)?
        .trim_end()
        .to_string())
}
