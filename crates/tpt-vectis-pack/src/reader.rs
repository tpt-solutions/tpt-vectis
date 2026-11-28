// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pack readers.
//!
//! * [`PackReader`] borrows a byte slice and returns section slices without copying.
//! * [`MappedPack`] memory-maps a file and wraps a [`PackReader`].
//! * [`StreamReader`] reads the header and TOC, then loads only the sections requested.
//!
//! Every section read verifies its SHA-256 before the bytes are returned.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use ed25519_dalek::VerifyingKey;
use memmap2::Mmap;
use tpt_vectis_cas::{sha256, ContentId};

use crate::format::{
    root_hash, SectionKind, TocEntry, FORMAT_VERSION, HEADER_LEN, MAGIC, MAX_SECTIONS,
    TOC_ENTRY_LEN,
};
use crate::signing::verify_root;
use crate::{PackError, Table};

/// Result of a successful [`PackReader::verify`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    /// Root hash over all non-signature sections.
    pub root: ContentId,
    /// Number of sections checked.
    pub sections: usize,
    /// The signer's public key, if the pack is signed.
    pub signer: Option<[u8; 32]>,
}

/// Zero-copy reader over borrowed bytes.
#[derive(Debug, Clone)]
pub struct PackReader<'a> {
    bytes: &'a [u8],
    toc: Vec<TocEntry>,
}

impl<'a> PackReader<'a> {
    /// Parse the header and table of contents. Section bodies are not read or hashed yet.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, PackError> {
        if bytes.len() < HEADER_LEN {
            return Err(PackError::Truncated("header"));
        }
        let mut header = [0u8; HEADER_LEN];
        header.copy_from_slice(&bytes[..HEADER_LEN]);
        let count = parse_header(&header)?;
        let toc_end = HEADER_LEN + count as usize * TOC_ENTRY_LEN;
        if bytes.len() < toc_end {
            return Err(PackError::Truncated("table of contents"));
        }
        let toc = parse_toc(count, &bytes[HEADER_LEN..toc_end], bytes.len() as u64)?;
        Ok(Self { bytes, toc })
    }

    /// The table of contents, in file order.
    pub fn toc(&self) -> &[TocEntry] {
        &self.toc
    }

    /// Whether a section of this kind is present.
    pub fn has(&self, kind: SectionKind) -> bool {
        self.entry(kind).is_some()
    }

    /// The TOC entry for `kind`.
    pub fn entry(&self, kind: SectionKind) -> Option<&TocEntry> {
        self.toc.iter().find(|e| e.kind == kind)
    }

    /// Borrow a section after verifying its hash.
    pub fn section(&self, kind: SectionKind) -> Result<&'a [u8], PackError> {
        let entry = self.entry(kind).ok_or(PackError::SectionMissing(kind))?;
        let data = slice_of(self.bytes, entry)?;
        if sha256(data) != entry.hash {
            return Err(PackError::HashMismatch(kind));
        }
        Ok(data)
    }

    /// Decode a table section.
    pub fn table(&self, kind: SectionKind) -> Result<Table, PackError> {
        Table::decode(self.section(kind)?)
    }

    /// Root hash over all non-signature sections, computed from TOC hashes only.
    pub fn root_hash(&self) -> ContentId {
        root_entries(&self.toc)
    }

    /// Check every section hash. If the pack is signed, check the signature against the root.
    /// When `trusted` is given, the pack must be signed by exactly that key.
    pub fn verify(&self, trusted: Option<&VerifyingKey>) -> Result<VerifyReport, PackError> {
        for entry in &self.toc {
            self.section(entry.kind)?;
        }
        let root = self.root_hash();
        let signer = match self.entry(SectionKind::Signatures) {
            Some(_) => {
                let body = self.section(SectionKind::Signatures)?;
                Some(verify_root(body, &root, trusted)?.to_bytes())
            }
            None => {
                if trusted.is_some() {
                    return Err(PackError::Signature(
                        "pack is unsigned but a trusted key was required".into(),
                    ));
                }
                None
            }
        };
        Ok(VerifyReport {
            root,
            sections: self.toc.len(),
            signer,
        })
    }
}

/// A pack loaded from a memory-mapped file.
#[derive(Debug)]
pub struct MappedPack {
    map: Mmap,
}

impl MappedPack {
    /// Map `path` read-only.
    #[allow(unsafe_code)]
    pub fn open(path: &Path) -> Result<Self, PackError> {
        let file = File::open(path)?;
        if file.metadata()?.len() < HEADER_LEN as u64 {
            return Err(PackError::Truncated("header"));
        }
        // SAFETY: the mapping is read-only and lives as long as `MappedPack`. The format
        // guarantees nothing about concurrent writers. Packs are written atomically by
        // replacing the file, and loaders should not modify packs in place.
        let map = unsafe { Mmap::map(&file)? };
        Ok(Self { map })
    }

    /// A zero-copy reader over the mapped bytes.
    pub fn reader(&self) -> Result<PackReader<'_>, PackError> {
        PackReader::parse(&self.map)
    }
}

/// Reads sections on demand from any seekable source.
#[derive(Debug)]
pub struct StreamReader<R> {
    inner: R,
    toc: Vec<TocEntry>,
    file_len: u64,
}

impl<R: Read + Seek> StreamReader<R> {
    /// Read the header and TOC. Section bodies stay on the source until requested.
    pub fn open(mut inner: R) -> Result<Self, PackError> {
        inner.seek(SeekFrom::Start(0))?;
        let mut header = [0u8; HEADER_LEN];
        inner
            .read_exact(&mut header)
            .map_err(|_| PackError::Truncated("header"))?;
        let count = parse_header(&header)?;
        let mut toc_bytes = vec![0u8; count as usize * TOC_ENTRY_LEN];
        inner
            .read_exact(&mut toc_bytes)
            .map_err(|_| PackError::Truncated("table of contents"))?;
        let file_len = inner.seek(SeekFrom::End(0))?;
        let toc = parse_toc(count, &toc_bytes, file_len)?;
        Ok(Self {
            inner,
            toc,
            file_len,
        })
    }

    /// The table of contents.
    pub fn toc(&self) -> &[TocEntry] {
        &self.toc
    }

    /// Total file length in bytes.
    pub fn file_len(&self) -> u64 {
        self.file_len
    }

    /// Read and verify one section.
    pub fn load(&mut self, kind: SectionKind) -> Result<Vec<u8>, PackError> {
        let entry = *self
            .toc
            .iter()
            .find(|e| e.kind == kind)
            .ok_or(PackError::SectionMissing(kind))?;
        self.inner.seek(SeekFrom::Start(entry.offset))?;
        let mut data = vec![0u8; entry.length as usize];
        self.inner
            .read_exact(&mut data)
            .map_err(|_| PackError::Truncated("section body"))?;
        if sha256(&data) != entry.hash {
            return Err(PackError::HashMismatch(kind));
        }
        Ok(data)
    }

    /// Read and decode one table section.
    pub fn load_table(&mut self, kind: SectionKind) -> Result<Table, PackError> {
        Table::decode(&self.load(kind)?)
    }
}

fn parse_header(header: &[u8; HEADER_LEN]) -> Result<u32, PackError> {
    if header[0..4] != MAGIC {
        return Err(PackError::BadMagic);
    }
    let version = u16::from_le_bytes([header[4], header[5]]);
    if version != FORMAT_VERSION {
        return Err(PackError::UnsupportedVersion(version));
    }
    if header[6..8] != [0, 0] {
        return Err(PackError::ReservedNonZero("flags"));
    }
    if header[12..16] != [0, 0, 0, 0] {
        return Err(PackError::ReservedNonZero("header reserved"));
    }
    let count = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    if count > MAX_SECTIONS {
        return Err(PackError::TooManySections(count));
    }
    Ok(count)
}

/// Parse `count` TOC entries from `region` and validate them against `file_len`.
fn parse_toc(count: u32, region: &[u8], file_len: u64) -> Result<Vec<TocEntry>, PackError> {
    let header_end = (HEADER_LEN + count as usize * TOC_ENTRY_LEN) as u64;
    let mut entries: Vec<TocEntry> = Vec::with_capacity(count as usize);
    for raw in region.chunks_exact(TOC_ENTRY_LEN) {
        let kind_value = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        let kind = SectionKind::from_u32(kind_value)?;
        if raw[4..8] != [0, 0, 0, 0] {
            return Err(PackError::ReservedNonZero("toc reserved"));
        }
        let offset = read_u64(&raw[8..16]);
        let length = read_u64(&raw[16..24]);
        let mut hash = [0u8; 32];
        hash.copy_from_slice(&raw[24..56]);

        if entries.iter().any(|e| e.kind == kind) {
            return Err(PackError::DuplicateSection(kind));
        }
        if offset % crate::format::ALIGN != 0 {
            return Err(PackError::Misaligned(kind));
        }
        let end = offset.checked_add(length);
        match end {
            Some(end) if offset >= header_end && end <= file_len => {}
            _ => return Err(PackError::BadRange(kind)),
        }
        entries.push(TocEntry {
            kind,
            offset,
            length,
            hash: ContentId(hash),
        });
    }

    // Sections must not overlap. Padding between them is allowed.
    let mut spans: Vec<(u64, u64, SectionKind)> = entries
        .iter()
        .map(|e| (e.offset, e.offset + e.length, e.kind))
        .collect();
    spans.sort_by_key(|s| s.0);
    for pair in spans.windows(2) {
        if pair[1].0 < pair[0].1 {
            return Err(PackError::BadRange(pair[1].2));
        }
    }
    Ok(entries)
}

fn read_u64(bytes: &[u8]) -> u64 {
    let mut arr = [0u8; 8];
    arr.copy_from_slice(bytes);
    u64::from_le_bytes(arr)
}

fn slice_of<'a>(bytes: &'a [u8], entry: &TocEntry) -> Result<&'a [u8], PackError> {
    let start = usize::try_from(entry.offset).map_err(|_| PackError::BadRange(entry.kind))?;
    let len = usize::try_from(entry.length).map_err(|_| PackError::BadRange(entry.kind))?;
    let end = start
        .checked_add(len)
        .ok_or(PackError::BadRange(entry.kind))?;
    bytes.get(start..end).ok_or(PackError::BadRange(entry.kind))
}

fn root_entries(toc: &[TocEntry]) -> ContentId {
    let mut pairs: Vec<(SectionKind, ContentId)> = toc
        .iter()
        .filter(|e| e.kind != SectionKind::Signatures)
        .map(|e| (e.kind, e.hash))
        .collect();
    pairs.sort_by_key(|p| p.0);
    root_hash(&pairs)
}
