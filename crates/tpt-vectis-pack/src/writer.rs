// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pack writer. Output depends only on the section contents, not on insertion order.

use std::collections::BTreeMap;

use ed25519_dalek::SigningKey;
use tpt_vectis_cas::sha256;

use crate::format::{
    align_up, root_hash, SectionKind, TocEntry, FORMAT_VERSION, HEADER_LEN, MAGIC, TOC_ENTRY_LEN,
};
use crate::signing::sign_root;
use crate::{PackError, Table};

/// Collects sections and serializes them to the `.nvpk` byte layout.
#[derive(Debug, Default, Clone)]
pub struct PackWriter {
    sections: BTreeMap<SectionKind, Vec<u8>>,
}

impl PackWriter {
    /// Empty writer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set a section from a table.
    pub fn set_table(&mut self, kind: SectionKind, table: &Table) -> Result<&mut Self, PackError> {
        self.set_raw(kind, table.encode())
    }

    /// Set a section from raw bytes. Signatures are managed by [`PackWriter::build_signed`].
    pub fn set_raw(&mut self, kind: SectionKind, bytes: Vec<u8>) -> Result<&mut Self, PackError> {
        if kind == SectionKind::Signatures {
            return Err(PackError::ReservedSection(kind));
        }
        self.sections.insert(kind, bytes);
        Ok(self)
    }

    /// Serialize without a signature.
    pub fn build(&self) -> Vec<u8> {
        assemble(&self.sections)
    }

    /// Serialize and sign the root hash with `key`.
    pub fn build_signed(&self, key: &SigningKey) -> Vec<u8> {
        let root = root_hash(&section_hashes(&self.sections));
        let mut all = self.sections.clone();
        all.insert(SectionKind::Signatures, sign_root(key, &root));
        assemble(&all)
    }
}

/// `(kind, sha256(body))` for every section except signatures, sorted by kind.
pub(crate) fn section_hashes(
    sections: &BTreeMap<SectionKind, Vec<u8>>,
) -> Vec<(SectionKind, tpt_vectis_cas::ContentId)> {
    sections
        .iter()
        .filter(|(kind, _)| **kind != SectionKind::Signatures)
        .map(|(kind, body)| (*kind, sha256(body)))
        .collect()
}

fn assemble(sections: &BTreeMap<SectionKind, Vec<u8>>) -> Vec<u8> {
    let count = sections.len();
    let mut offset = align_up((HEADER_LEN + count * TOC_ENTRY_LEN) as u64);
    let mut toc = Vec::with_capacity(count);
    for (kind, body) in sections {
        let length = body.len() as u64;
        toc.push(TocEntry {
            kind: *kind,
            offset,
            length,
            hash: sha256(body),
        });
        offset = align_up(offset + length);
    }

    let mut out = Vec::with_capacity(offset as usize);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // flags
    out.extend_from_slice(&(count as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved
    for entry in &toc {
        out.extend_from_slice(&entry.encode());
    }
    for (entry, body) in toc.iter().zip(sections.values()) {
        out.resize(entry.offset as usize, 0);
        out.extend_from_slice(body);
    }
    // No trailing padding: the file ends exactly where the last section ends.
    let expected_len = toc
        .last()
        .map_or((HEADER_LEN + count * TOC_ENTRY_LEN) as u64, |e| {
            e.offset + e.length
        });
    debug_assert_eq!(out.len() as u64, expected_len);
    out
}
