// SPDX-License-Identifier: MIT OR Apache-2.0
//! Nova Pack (`.nvpk`): the bundle format that tpt-nova loads.
//!
//! The byte layout is documented in DESIGN.md, section 7.3. Summary:
//!
//! * Fixed 16-byte header, then a table of contents of 56-byte entries, then 8-byte-aligned
//!   sections. All integers are little-endian.
//! * Every section carries a SHA-256 hash. Reads verify it.
//! * A root hash covers every section except signatures. An optional ed25519 signature
//!   covers the root.
//! * Delta packs (`Patch` section) replace only the sections that changed.
//!
//! Readers: [`PackReader`] (borrowed bytes, zero-copy), [`MappedPack`] (memory-mapped file),
//! and [`StreamReader`] (loads only the sections you ask for).

mod format;
mod patch;
mod reader;
mod signing;
mod table;
mod writer;

pub use format::{SectionKind, TocEntry, FORMAT_VERSION, HEADER_LEN, MAGIC, TOC_ENTRY_LEN};
pub use patch::{apply_patch, make_patch};
pub use reader::{MappedPack, PackReader, StreamReader, VerifyReport};
pub use signing::{generate_signing_key_from_seed, PUBLIC_KEY_LEN, SIGNATURE_LEN};
pub use table::Table;
pub use writer::PackWriter;

use std::fmt;

/// Errors from reading, writing, verifying, or patching packs.
#[derive(Debug, thiserror::Error)]
pub enum PackError {
    /// Filesystem failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// The file does not start with `NVPK`.
    #[error("not a Nova Pack: bad magic")]
    BadMagic,
    /// The format version is not one this reader understands.
    #[error("unsupported Nova Pack format version {0}")]
    UnsupportedVersion(u16),
    /// Reserved header or TOC fields are non-zero.
    #[error("reserved field is non-zero: {0}")]
    ReservedNonZero(&'static str),
    /// The file ends before a structure it declares.
    #[error("pack is truncated: {0}")]
    Truncated(&'static str),
    /// The table of contents names a section kind this version does not know.
    #[error("unknown section kind {0}")]
    UnknownSection(u32),
    /// A section appears twice.
    #[error("duplicate section {0:?}")]
    DuplicateSection(SectionKind),
    /// A section offset is not 8-byte aligned.
    #[error("section {0:?} is not 8-byte aligned")]
    Misaligned(SectionKind),
    /// A section extends outside the file or overlaps another section.
    #[error("section {0:?} has an invalid offset or length")]
    BadRange(SectionKind),
    /// The table of contents declares an unreasonable number of sections.
    #[error("too many sections: {0}")]
    TooManySections(u32),
    /// A required section is absent.
    #[error("section {0:?} is missing")]
    SectionMissing(SectionKind),
    /// Section bytes do not match the hash in the table of contents.
    #[error("section {0:?} failed its hash check (corrupt or tampered)")]
    HashMismatch(SectionKind),
    /// A table body is malformed.
    #[error("malformed table: {0}")]
    BadTable(String),
    /// Signature is missing, malformed, or does not verify.
    #[error("signature error: {0}")]
    Signature(String),
    /// Patch does not apply to the given base.
    #[error("patch error: {0}")]
    Patch(String),
    /// Caller tried to write a section kind the writer manages itself.
    #[error("section {0:?} cannot be written directly")]
    ReservedSection(SectionKind),
}

/// Helper for printing a fingerprint of a public key.
pub(crate) struct Hex<'a>(pub &'a [u8]);

impl fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}
