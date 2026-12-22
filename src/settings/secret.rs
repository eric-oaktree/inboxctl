//! Keeps resolved passwords out of plaintext memory. A secret is stored
//! XOR-encrypted with a SipHash keystream keyed by a random salt generated
//! once per process start, so a heap scan, crash dump, or swapped page
//! doesn't contain the password verbatim. The salt lives only in this
//! process; sealed values are meaningless across restarts.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Per-start random salt keying the keystream.
fn salt() -> &'static RandomState {
    static SALT: OnceLock<RandomState> = OnceLock::new();
    SALT.get_or_init(RandomState::new)
}

/// A secret held encrypted in memory. `Debug` and comparisons are
/// intentionally not derived so the plaintext can't leak through them.
pub struct Sealed {
    nonce: u64,
    cipher: Vec<u8>,
}

impl Sealed {
    pub fn seal(plaintext: &str) -> Self {
        static NEXT_NONCE: AtomicU64 = AtomicU64::new(0);
        let nonce = NEXT_NONCE.fetch_add(1, Ordering::Relaxed);
        let mut cipher = plaintext.as_bytes().to_vec();
        apply_keystream(nonce, &mut cipher);
        Sealed { nonce, cipher }
    }

    /// Decrypts into a fresh `String`. Callers should keep the result
    /// short-lived rather than storing it.
    pub fn reveal(&self) -> String {
        let mut bytes = self.cipher.clone();
        apply_keystream(self.nonce, &mut bytes);
        String::from_utf8(bytes).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
    }
}

fn apply_keystream(nonce: u64, buf: &mut [u8]) {
    for (block, chunk) in buf.chunks_mut(8).enumerate() {
        let mut hasher = salt().build_hasher();
        hasher.write_u64(nonce);
        hasher.write_u64(block as u64);
        let key = hasher.finish().to_le_bytes();
        for (byte, k) in chunk.iter_mut().zip(key) {
            *byte ^= k;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Sealed;

    #[test]
    fn seal_reveal_round_trips() {
        let sealed = Sealed::seal("hunter2 — päss");
        assert_eq!(sealed.reveal(), "hunter2 — päss");
        assert_eq!(sealed.reveal(), "hunter2 — päss");
    }

    #[test]
    fn stored_bytes_are_not_plaintext() {
        let secret = "a secret longer than one keystream block";
        let sealed = Sealed::seal(secret);
        assert_ne!(sealed.cipher, secret.as_bytes());
    }

    #[test]
    fn distinct_secrets_use_distinct_keystreams() {
        let a = Sealed::seal("same text");
        let b = Sealed::seal("same text");
        assert_ne!(a.cipher, b.cipher);
        assert_eq!(a.reveal(), b.reveal());
    }
}
