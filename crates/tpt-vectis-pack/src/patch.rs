// SPDX-License-Identifier: MIT OR Apache-2.0
//! Content-addressed delta packs.
//!
//! A patch is a normal pack with one `Patch` section. That section is a table with:
//! * `base_root`: 32 bytes. Root hash of the pack the patch applies to.
//! * `target_root`: 32 bytes. Root hash of the result.
//! * `replaces`: u32 section kinds that the patch carries and that overwrite or add.
//! * `removes`: u32 section kinds to delete from the base.
//!
//! Only changed sections are stored. Applying a patch checks the base root first and the
//! result root last, so a wrong base or a corrupted patch cannot produce a silently bad pack.
//! The result is unsigned. Re-sign it with the production key.

use crate::format::SectionKind;
use crate::reader::PackReader;
use crate::writer::PackWriter;
use crate::{PackError, Table};

const PATCH_BASE: &str = "base_root";
const PATCH_TARGET: &str = "target_root";
const PATCH_REPLACES: &str = "replaces";
const PATCH_REMOVES: &str = "removes";

/// Build a patch that turns `base` into `target`. Both are pack file bytes.
pub fn make_patch(base: &[u8], target: &[u8]) -> Result<Vec<u8>, PackError> {
    let base_reader = PackReader::parse(base)?;
    let target_reader = PackReader::parse(target)?;

    let mut writer = PackWriter::new();
    let mut replaces = Vec::new();
    for entry in target_reader.toc() {
        if entry.kind == SectionKind::Signatures {
            continue;
        }
        let new_bytes = target_reader.section(entry.kind)?;
        let unchanged =
            base_reader.has(entry.kind) && base_reader.section(entry.kind)? == new_bytes;
        if !unchanged {
            replaces.push(entry.kind);
            writer.set_raw(entry.kind, new_bytes.to_vec())?;
        }
    }
    let removes: Vec<SectionKind> = base_reader
        .toc()
        .iter()
        .map(|e| e.kind)
        .filter(|k| *k != SectionKind::Signatures && !target_reader.has(*k))
        .collect();

    let mut meta = Table::new();
    meta.push(PATCH_BASE, base_reader.root_hash().0.to_vec())?;
    meta.push(PATCH_TARGET, target_reader.root_hash().0.to_vec())?;
    meta.push(PATCH_REPLACES, encode_kinds(&replaces))?;
    meta.push(PATCH_REMOVES, encode_kinds(&removes))?;
    writer.set_table(SectionKind::Patch, &meta)?;
    Ok(writer.build())
}

/// Apply `patch` to `base`, returning the unsigned target pack bytes.
pub fn apply_patch(base: &[u8], patch: &[u8]) -> Result<Vec<u8>, PackError> {
    let base_reader = PackReader::parse(base)?;
    let patch_reader = PackReader::parse(patch)?;
    let meta = patch_reader.table(SectionKind::Patch)?;

    let base_root = hash_field(&meta, PATCH_BASE)?;
    if base_reader.root_hash() != base_root {
        return Err(PackError::Patch(
            "base pack does not match the patch's base_root".into(),
        ));
    }
    let target_root = hash_field(&meta, PATCH_TARGET)?;
    let replaces = decode_kinds(field(&meta, PATCH_REPLACES)?)?;
    let removes = decode_kinds(field(&meta, PATCH_REMOVES)?)?;
    for kind in replaces.iter().chain(&removes) {
        if matches!(kind, SectionKind::Signatures | SectionKind::Patch) {
            return Err(PackError::Patch(format!(
                "patch may not touch section {kind:?}"
            )));
        }
    }

    let mut writer = PackWriter::new();
    for entry in base_reader.toc() {
        let kind = entry.kind;
        if kind == SectionKind::Signatures || replaces.contains(&kind) || removes.contains(&kind) {
            continue;
        }
        writer.set_raw(kind, base_reader.section(kind)?.to_vec())?;
    }
    for kind in &replaces {
        writer.set_raw(*kind, patch_reader.section(*kind)?.to_vec())?;
    }
    let result = writer.build();

    let result_reader = PackReader::parse(&result)?;
    if result_reader.root_hash() != target_root {
        return Err(PackError::Patch(
            "patched result does not match the patch's target_root".into(),
        ));
    }
    Ok(result)
}

fn field<'t>(meta: &'t Table, name: &str) -> Result<&'t [u8], PackError> {
    meta.get(name)
        .ok_or_else(|| PackError::Patch(format!("patch metadata is missing `{name}`")))
}

fn hash_field(meta: &Table, name: &str) -> Result<tpt_vectis_cas::ContentId, PackError> {
    let bytes = field(meta, name)?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| PackError::Patch(format!("`{name}` must be 32 bytes")))?;
    Ok(tpt_vectis_cas::ContentId(arr))
}

fn encode_kinds(kinds: &[SectionKind]) -> Vec<u8> {
    kinds
        .iter()
        .flat_map(|k| k.as_u32().to_le_bytes())
        .collect()
}

fn decode_kinds(bytes: &[u8]) -> Result<Vec<SectionKind>, PackError> {
    if bytes.len() % 4 != 0 {
        return Err(PackError::Patch(
            "kind list length is not a multiple of 4".into(),
        ));
    }
    bytes
        .chunks_exact(4)
        .map(|c| SectionKind::from_u32(u32::from_le_bytes([c[0], c[1], c[2], c[3]])))
        .collect()
}
