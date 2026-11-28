// SPDX-License-Identifier: MIT OR Apache-2.0
//! Integration tests for the `.nvpk` format: round trips, determinism, signing, mmap,
//! streaming, patches, and corruption detection.

use std::cell::Cell;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::rc::Rc;

use tpt_vectis_pack::{
    apply_patch, generate_signing_key_from_seed, make_patch, MappedPack, PackError, PackReader,
    PackWriter, SectionKind, StreamReader, Table, HEADER_LEN, TOC_ENTRY_LEN,
};

fn key() -> ed25519_dalek::SigningKey {
    generate_signing_key_from_seed(&[42u8; 32])
}

fn manifest_table(name: &str) -> Table {
    let mut t = Table::new();
    t.push("name", name.as_bytes().to_vec()).unwrap();
    t.push("nova", b">=0.4.0,<0.6.0".to_vec()).unwrap();
    t
}

/// A representative pack. `assets_len` lets tests choose a large payload.
fn sample_writer(assets_len: usize) -> PackWriter {
    let mut w = PackWriter::new();
    w.set_table(SectionKind::Manifest, &manifest_table("demo"))
        .unwrap();
    w.set_raw(
        SectionKind::Assets,
        (0..assets_len).map(|i| (i % 251) as u8).collect(),
    )
    .unwrap();
    w.set_raw(SectionKind::Drivers, vec![0xAB; 37]).unwrap();
    w.set_raw(SectionKind::DebugSymbols, b"symbols".to_vec())
        .unwrap();
    w
}

#[test]
fn round_trip_unsigned() {
    let bytes = sample_writer(100).build();
    let reader = PackReader::parse(&bytes).unwrap();
    let report = reader.verify(None).unwrap();
    assert_eq!(report.sections, 4);
    assert_eq!(report.signer, None);
    assert_eq!(
        reader.table(SectionKind::Manifest).unwrap(),
        manifest_table("demo")
    );
    assert_eq!(
        reader.section(SectionKind::Drivers).unwrap(),
        &[0xAB; 37][..]
    );
}

#[test]
fn output_is_deterministic_regardless_of_insertion_order() {
    let mut a = PackWriter::new();
    a.set_raw(SectionKind::Assets, vec![1, 2, 3]).unwrap();
    a.set_raw(SectionKind::Manifest, vec![9]).unwrap();

    let mut b = PackWriter::new();
    b.set_raw(SectionKind::Manifest, vec![9]).unwrap();
    b.set_raw(SectionKind::Assets, vec![1, 2, 3]).unwrap();

    assert_eq!(a.build(), b.build());
    assert_eq!(a.build_signed(&key()), b.build_signed(&key()));
}

#[test]
fn layout_matches_documented_format() {
    let bytes = sample_writer(10).build();
    assert_eq!(&bytes[0..4], b"NVPK");
    assert_eq!(
        u16::from_le_bytes([bytes[4], bytes[5]]),
        1,
        "format version, LE"
    );
    assert_eq!(
        u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
        4,
        "section count"
    );
    // First TOC entry starts at byte 16 and its offset is 8-byte aligned and after the TOC.
    let first_offset =
        u64::from_le_bytes(bytes[HEADER_LEN + 8..HEADER_LEN + 16].try_into().unwrap());
    assert_eq!(first_offset % 8, 0);
    assert!(first_offset >= (HEADER_LEN + 4 * TOC_ENTRY_LEN) as u64);
}

#[test]
fn signed_pack_verifies_and_pins_signer() {
    let k = key();
    let bytes = sample_writer(64).build_signed(&k);
    let reader = PackReader::parse(&bytes).unwrap();
    let report = reader.verify(Some(&k.verifying_key())).unwrap();
    assert_eq!(report.signer, Some(*k.verifying_key().as_bytes()));

    let other = generate_signing_key_from_seed(&[1u8; 32]);
    assert!(reader.verify(Some(&other.verifying_key())).is_err());
}

#[test]
fn requiring_trust_on_unsigned_pack_fails() {
    let bytes = sample_writer(8).build();
    let reader = PackReader::parse(&bytes).unwrap();
    assert!(reader.verify(Some(&key().verifying_key())).is_err());
}

#[test]
fn reserved_kinds_cannot_be_written_directly() {
    let mut w = PackWriter::new();
    assert!(matches!(
        w.set_raw(SectionKind::Signatures, vec![0]),
        Err(PackError::ReservedSection(SectionKind::Signatures))
    ));
}

#[test]
fn mmap_reader_matches_in_memory_reader() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("world.nvpk");
    let bytes = sample_writer(4096).build_signed(&key());
    std::fs::write(&path, &bytes).unwrap();

    let mapped = MappedPack::open(&path).unwrap();
    let reader = mapped.reader().unwrap();
    reader.verify(None).unwrap();
    assert_eq!(
        reader.section(SectionKind::Assets).unwrap(),
        PackReader::parse(&bytes)
            .unwrap()
            .section(SectionKind::Assets)
            .unwrap()
    );
}

#[test]
fn empty_file_is_truncated_not_a_panic() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.nvpk");
    std::fs::write(&path, b"").unwrap();
    assert!(matches!(
        MappedPack::open(&path),
        Err(PackError::Truncated(_))
    ));
}

/// Wraps a reader and counts bytes actually read from the underlying source.
struct Counting<R> {
    inner: R,
    read: Rc<Cell<u64>>,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read.set(self.read.get() + n as u64);
        Ok(n)
    }
}

impl<R: Seek> Seek for Counting<R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

#[test]
fn streaming_reader_loads_only_requested_sections() {
    let bytes = sample_writer(1 << 20).build();
    let read = Rc::new(Cell::new(0));
    let source = Counting {
        inner: Cursor::new(bytes.clone()),
        read: Rc::clone(&read),
    };
    let mut stream = StreamReader::open(source).unwrap();
    let after_open = read.get();

    let manifest = stream.load_table(SectionKind::Manifest).unwrap();
    assert_eq!(manifest, manifest_table("demo"));
    let total_read = read.get();
    assert!(
        total_read < bytes.len() as u64 / 100,
        "read {total_read} of {} bytes; partial loading should skip the 1 MiB asset section",
        bytes.len()
    );
    assert!(after_open < 1024, "opening reads only header and TOC");
}

#[test]
fn streaming_and_zero_copy_agree() {
    let bytes = sample_writer(333).build();
    let zero_copy = PackReader::parse(&bytes).unwrap();
    let mut stream = StreamReader::open(Cursor::new(bytes.clone())).unwrap();
    for kind in [
        SectionKind::Manifest,
        SectionKind::Assets,
        SectionKind::Drivers,
    ] {
        assert_eq!(stream.load(kind).unwrap(), zero_copy.section(kind).unwrap());
    }
}

#[test]
fn delta_patch_carries_only_changed_sections_and_round_trips() {
    let mut base_w = sample_writer(50_000);
    base_w
        .set_raw(SectionKind::Compatibility, b"compat v1".to_vec())
        .unwrap();
    let base = base_w.build();

    // Target: drivers change, compatibility changes, debug symbols are dropped, assets unchanged.
    let mut target_w = PackWriter::new();
    target_w
        .set_table(SectionKind::Manifest, &manifest_table("demo"))
        .unwrap();
    target_w
        .set_raw(
            SectionKind::Assets,
            (0..50_000).map(|i| (i % 251) as u8).collect(),
        )
        .unwrap();
    target_w
        .set_raw(SectionKind::Drivers, vec![0xCD; 64])
        .unwrap();
    target_w
        .set_raw(SectionKind::Compatibility, b"compat v2".to_vec())
        .unwrap();
    let target = target_w.build();

    let patch = make_patch(&base, &target).unwrap();
    assert!(
        patch.len() < target.len() / 10,
        "patch carries only the changed sections"
    );

    let applied = apply_patch(&base, &patch).unwrap();
    assert_eq!(
        applied, target,
        "patched pack is byte-identical to the target"
    );
}

#[test]
fn patch_refuses_wrong_base() {
    let base = sample_writer(10).build();
    let mut other_w = sample_writer(10);
    other_w.set_raw(SectionKind::Drivers, vec![0; 3]).unwrap();
    let target = other_w.build();
    let patch = make_patch(&base, &target).unwrap();

    let wrong_base = sample_writer(11).build();
    assert!(matches!(
        apply_patch(&wrong_base, &patch),
        Err(PackError::Patch(_))
    ));
}

/// Byte ranges covered by the header, TOC, and section bodies. Padding is excluded.
fn covered_bytes(bytes: &[u8]) -> Vec<bool> {
    let reader = PackReader::parse(bytes).unwrap();
    let mut covered = vec![false; bytes.len()];
    let header_and_toc = HEADER_LEN + reader.toc().len() * TOC_ENTRY_LEN;
    covered[..header_and_toc].fill(true);
    for entry in reader.toc() {
        for i in entry.offset..entry.offset + entry.length {
            covered[i as usize] = true;
        }
    }
    covered
}

fn check(bytes: &[u8]) -> Result<(), PackError> {
    let reader = PackReader::parse(bytes)?;
    reader.verify(None).map(|_| ())
}

#[test]
fn every_single_byte_corruption_in_covered_bytes_is_detected() {
    // Signed, so that the root hash (which covers section kinds and counts) is also checked.
    let k = key();
    let bytes = sample_writer(40).build_signed(&k);
    let covered = covered_bytes(&bytes);
    let trusted = k.verifying_key();
    let check_trusted = |b: &[u8]| -> Result<(), PackError> {
        PackReader::parse(b)?.verify(Some(&trusted)).map(|_| ())
    };
    assert!(check_trusted(&bytes).is_ok());

    for i in 0..bytes.len() {
        if !covered[i] {
            continue;
        }
        for flip in [0x01u8, 0x80, 0xFF] {
            let mut mutated = bytes.clone();
            mutated[i] ^= flip;
            assert!(
                check_trusted(&mutated).is_err(),
                "corruption at byte {i} (xor {flip:#04x}) went undetected"
            );
        }
    }
}

#[test]
fn every_truncation_is_rejected_without_panicking() {
    let bytes = sample_writer(40).build_signed(&key());
    for cut in 0..bytes.len() {
        assert!(
            check(&bytes[..cut]).is_err(),
            "truncation to {cut} bytes accepted"
        );
    }
}

#[test]
fn random_multi_byte_mutations_never_panic() {
    // Deterministic xorshift, so failures reproduce.
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let base = sample_writer(200).build_signed(&key());
    for _ in 0..3000 {
        let mut mutated = base.clone();
        let edits = 1 + (next() % 8) as usize;
        for _ in 0..edits {
            let idx = (next() as usize) % mutated.len();
            mutated[idx] = next() as u8;
        }
        if next() % 5 == 0 {
            let cut = (next() as usize) % mutated.len();
            mutated.truncate(cut);
        }
        // Either outcome is fine. The only requirement is no panic.
        let _ = check(&mutated);
    }
}

#[test]
fn huge_declared_section_count_is_refused_before_allocation() {
    let mut bytes = sample_writer(1).build();
    bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        PackReader::parse(&bytes),
        Err(PackError::TooManySections(_))
    ));
}

#[test]
fn unknown_version_is_rejected() {
    let mut bytes = sample_writer(1).build();
    bytes[4..6].copy_from_slice(&7u16.to_le_bytes());
    assert!(matches!(
        PackReader::parse(&bytes),
        Err(PackError::UnsupportedVersion(7))
    ));
}
