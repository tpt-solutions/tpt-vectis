// SPDX-License-Identifier: MIT OR Apache-2.0
//! Canonical encoding for hashed structures.
//!
//! Every field is written with an explicit width and little-endian byte order. Strings
//! and byte slices are prefixed with their u64 length. Two different field sequences
//! therefore never encode to the same bytes.

use crate::hash::ContentId;

/// Appends canonical fields to an internal buffer.
#[derive(Debug, Default, Clone)]
pub struct Encoder {
    buf: Vec<u8>,
}

impl Encoder {
    /// Create an empty encoder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Append a u32 (little-endian).
    pub fn put_u32(&mut self, value: u32) -> &mut Self {
        self.buf.extend_from_slice(&value.to_le_bytes());
        self
    }

    /// Append a u64 (little-endian).
    pub fn put_u64(&mut self, value: u64) -> &mut Self {
        self.buf.extend_from_slice(&value.to_le_bytes());
        self
    }

    /// Append length-prefixed bytes.
    pub fn put_bytes(&mut self, value: &[u8]) -> &mut Self {
        self.put_u64(value.len() as u64);
        self.buf.extend_from_slice(value);
        self
    }

    /// Append a length-prefixed UTF-8 string.
    pub fn put_str(&mut self, value: &str) -> &mut Self {
        self.put_bytes(value.as_bytes())
    }

    /// Append a content id as 32 raw bytes (fixed width, no prefix needed).
    pub fn put_id(&mut self, id: &ContentId) -> &mut Self {
        self.buf.extend_from_slice(&id.0);
        self
    }

    /// The encoded bytes.
    pub fn finish(self) -> Vec<u8> {
        self.buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_prefixing_prevents_ambiguity() {
        let mut a = Encoder::new();
        a.put_str("ab").put_str("c");
        let mut b = Encoder::new();
        b.put_str("a").put_str("bc");
        assert_ne!(a.finish(), b.finish());
    }
}
