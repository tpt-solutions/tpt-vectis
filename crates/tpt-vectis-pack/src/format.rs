// SPDX-License-Identifier: MIT OR Apache-2.0
//! Constants, section kinds, and the root-hash definition for format version 1.

use tpt_vectis_cas::{sha256, ContentId, Encoder};

use crate::PackError;

/// File magic: ASCII `NVPK`.
pub const MAGIC: [u8; 4] = *b"NVPK";
/// The only format version this crate reads and writes.
pub const FORMAT_VERSION: u16 = 1;
/// Fixed header size in bytes.
pub const HEADER_LEN: usize = 16;
/// Size of one table-of-contents entry in bytes.
pub const TOC_ENTRY_LEN: usize = 56;
/// Section bodies start on this alignment.
pub const ALIGN: u64 = 8;
/// Upper bound on the section count, so a hostile header cannot force huge allocations.
pub const MAX_SECTIONS: u32 = 64;

const ROOT_DOMAIN: &str = "tpt-vectis/nvpk-root/v1";

/// Section kinds defined by format version 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SectionKind {
    /// Pack manifest (name, target Nova range, project metadata).
    Manifest = 1,
    /// Component schemas.
    Schemas = 2,
    /// Asset blobs.
    Assets = 3,
    /// Driver bundles and their manifests.
    Drivers = 4,
    /// Compatibility metadata and adapters.
    Compatibility = 5,
    /// ed25519 public key and signature over the root hash.
    Signatures = 6,
    /// Optional debug symbols.
    DebugSymbols = 7,
    /// Delta-pack metadata.
    Patch = 8,
}

impl SectionKind {
    /// Decode a raw kind value.
    pub fn from_u32(value: u32) -> Result<Self, PackError> {
        Ok(match value {
            1 => Self::Manifest,
            2 => Self::Schemas,
            3 => Self::Assets,
            4 => Self::Drivers,
            5 => Self::Compatibility,
            6 => Self::Signatures,
            7 => Self::DebugSymbols,
            8 => Self::Patch,
            other => return Err(PackError::UnknownSection(other)),
        })
    }

    /// The on-disk value.
    pub fn as_u32(self) -> u32 {
        self as u32
    }
}

/// One table-of-contents entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TocEntry {
    /// Section kind.
    pub kind: SectionKind,
    /// Absolute byte offset from the start of the file. Always a multiple of [`ALIGN`].
    pub offset: u64,
    /// Section length in bytes, excluding padding.
    pub length: u64,
    /// SHA-256 of the section bytes.
    pub hash: ContentId,
}

impl TocEntry {
    /// Encode as 56 little-endian bytes: kind, reserved, offset, length, hash.
    pub fn encode(&self) -> [u8; TOC_ENTRY_LEN] {
        let mut out = [0u8; TOC_ENTRY_LEN];
        out[0..4].copy_from_slice(&self.kind.as_u32().to_le_bytes());
        // out[4..8] reserved, zero
        out[8..16].copy_from_slice(&self.offset.to_le_bytes());
        out[16..24].copy_from_slice(&self.length.to_le_bytes());
        out[24..56].copy_from_slice(&self.hash.0);
        out
    }
}

/// Round `n` up to the next multiple of [`ALIGN`].
pub fn align_up(n: u64) -> u64 {
    (n + ALIGN - 1) & !(ALIGN - 1)
}

/// Root hash over `(kind, hash)` pairs, in the order given. Callers pass them sorted by kind.
pub fn root_hash(entries: &[(SectionKind, ContentId)]) -> ContentId {
    let mut enc = Encoder::new();
    enc.put_str(ROOT_DOMAIN).put_u64(entries.len() as u64);
    for (kind, hash) in entries {
        enc.put_u32(kind.as_u32()).put_id(hash);
    }
    sha256(&enc.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toc_entry_layout_is_fixed() {
        let entry = TocEntry {
            kind: SectionKind::Assets,
            offset: 0x0102_0304_0506_0708,
            length: 9,
            hash: ContentId([0xAB; 32]),
        };
        let bytes = entry.encode();
        assert_eq!(bytes.len(), TOC_ENTRY_LEN);
        assert_eq!(&bytes[0..4], &3u32.to_le_bytes());
        assert_eq!(&bytes[8..16], &0x0102_0304_0506_0708u64.to_le_bytes());
        assert_eq!(&bytes[24..56], &[0xAB; 32]);
    }

    #[test]
    fn unknown_kind_is_rejected() {
        assert!(matches!(
            SectionKind::from_u32(99),
            Err(PackError::UnknownSection(99))
        ));
        assert_eq!(SectionKind::from_u32(8).unwrap(), SectionKind::Patch);
    }
}
