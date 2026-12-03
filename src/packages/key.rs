//! What a set of requirements is cached under.

use indexmap::IndexMap;
use sha2::{Digest, Sha256};

use crate::agent::Version;

/// The key a set of requirements is cached under: a SHA-256, as
/// sixty-four lowercase hexadecimal characters.
///
/// The rules of what is hashed:
///
/// 1. **The requirements, sorted.** One line per requirement,
///    `name<op>version`, the lines sorted, so that two agents that
///    list the same requirements in another order share one cache.
/// 2. **Names as pip reads them.** A name is hashed normalized as
///    PEP 503 states: lowercase, every run of `-`, `_` and `.` one
///    `-`. `Typing_Extensions` and `typing-extensions` are one
///    package to pip, and one here.
/// 3. **The machine.** The architecture the program was built for is
///    hashed too. The cache is every container's of one image, and
///    one image may be built for more than one architecture, whose
///    installed files differ.
/// 4. **A version of the scheme**, first, so that a change to any of
///    this never reads a cache written under another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key(String);

impl Key {
    /// The key of `requirements`.
    pub fn of(requirements: &IndexMap<String, Version>) -> Key {
        let mut lines: Vec<String> = requirements
            .iter()
            .map(|(name, version)| format!("{}{version}", normalized(name)))
            .collect();
        lines.sort();
        let mut hasher = Sha256::new();
        // Rule 4, then rule 3.
        hasher.update(b"python-agent requirements 1\n");
        hasher.update(std::env::consts::ARCH.as_bytes());
        hasher.update(b"\n");
        for line in &lines {
            hasher.update(line.as_bytes());
            hasher.update(b"\n");
        }
        Key(hex(&hasher.finalize()))
    }

    /// The key, as it is stored.
    pub fn hex(&self) -> &str {
        &self.0
    }

    /// The number the key's lock is taken under: the first eight
    /// bytes of the SHA-256 of the key, as a signed integer. A
    /// database's advisory locks are numbered, and are the whole
    /// database's, so the number is a hash of its own and not a part
    /// of the key: another program's lock is the same number only by
    /// chance, and then costs a wait and nothing else.
    pub fn lock(&self) -> i64 {
        let digest = Sha256::digest(format!("python-agent requirements lock {}", self.0).as_bytes());
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&digest[..8]);
        i64::from_be_bytes(bytes)
    }
}

/// A package's name as PEP 503 normalizes one: rule 2.
fn normalized(name: &str) -> String {
    let mut normalized = String::with_capacity(name.len());
    let mut joined = false;
    for character in name.chars() {
        if matches!(character, '-' | '_' | '.') {
            if !joined {
                normalized.push('-');
            }
            joined = true;
        } else {
            normalized.extend(character.to_lowercase());
            joined = false;
        }
    }
    normalized
}

/// Bytes as lowercase hexadecimal.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
