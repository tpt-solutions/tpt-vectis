// SPDX-License-Identifier: MIT OR Apache-2.0
//! Content identifiers and hashing.

use std::fmt;

use sha2::{Digest, Sha256};

/// A 32-byte content digest.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentId(pub [u8; 32]);

impl ContentId {
    /// Lowercase hex encoding (64 characters).
    pub fn to_hex(self) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(64);
        for byte in self.0 {
            out.push(DIGITS[(byte >> 4) as usize] as char);
            out.push(DIGITS[(byte & 0x0f) as usize] as char);
        }
        out
    }

    /// Parse 64 hex characters (either case).
    pub fn from_hex(text: &str) -> Result<Self, HexError> {
        let bytes = text.as_bytes();
        if bytes.len() != 64 {
            return Err(HexError::BadLength(bytes.len()));
        }
        let mut out = [0u8; 32];
        for (i, pair) in bytes.chunks_exact(2).enumerate() {
            let hi = nibble(pair[0])?;
            let lo = nibble(pair[1])?;
            out[i] = (hi << 4) | lo;
        }
        Ok(Self(out))
    }
}

fn nibble(c: u8) -> Result<u8, HexError> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        b'A'..=b'F' => Ok(c - b'A' + 10),
        other => Err(HexError::BadDigit(other as char)),
    }
}

/// Errors from [`ContentId::from_hex`].
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum HexError {
    /// The input was not 64 characters long.
    #[error("expected 64 hex characters, got {0}")]
    BadLength(usize),
    /// The input contained a non-hex character.
    #[error("`{0}` is not a hex digit")]
    BadDigit(char),
}

impl fmt::Display for ContentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for ContentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentId({})", self.to_hex())
    }
}

/// A content hashing function. Implementations must be deterministic and stable across
/// platforms and versions. Changing the hash of an existing algorithm invalidates every cache.
pub trait ContentHasher: Send + Sync {
    /// Stable algorithm name, for example `sha256`. Recorded in pack manifests.
    fn name(&self) -> &'static str;

    /// Digest of `data`.
    fn hash(&self, data: &[u8]) -> ContentId;
}

/// SHA-256 via the `sha2` crate (MIT OR Apache-2.0).
#[derive(Debug, Default, Clone, Copy)]
pub struct Sha256Hasher;

impl ContentHasher for Sha256Hasher {
    fn name(&self) -> &'static str {
        "sha256"
    }

    fn hash(&self, data: &[u8]) -> ContentId {
        let digest = Sha256::digest(data);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        ContentId(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vector() {
        // SHA-256("abc")
        let id = Sha256Hasher.hash(b"abc");
        assert_eq!(
            id.to_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn hex_round_trip_and_errors() {
        let id = Sha256Hasher.hash(b"round trip");
        assert_eq!(ContentId::from_hex(&id.to_hex()).unwrap(), id);
        assert_eq!(
            ContentId::from_hex(&id.to_hex().to_uppercase()).unwrap(),
            id
        );
        assert_eq!(ContentId::from_hex("abc"), Err(HexError::BadLength(3)));
        let bad = "z".repeat(64);
        assert_eq!(ContentId::from_hex(&bad), Err(HexError::BadDigit('z')));
    }
}
