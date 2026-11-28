// SPDX-License-Identifier: MIT OR Apache-2.0
//! Content addressing for tpt-vectis.
//!
//! * [`ContentId`] and [`ContentHasher`]: 32-byte digests. The MVP hasher is SHA-256.
//! * [`Encoder`]: a canonical, length-prefixed byte encoding used before hashing,
//!   so that concatenation ambiguities cannot produce equal digests.
//! * [`CasStore`]: an on-disk object store with atomic writes and verify-on-read.
//! * [`BuildCache`]: maps node keys to output objects, with mark-and-sweep GC.

mod cache;
mod encode;
mod hash;
mod store;

pub use cache::{BuildCache, CachedOutput, GcReport};
pub use encode::Encoder;
pub use hash::{ContentHasher, ContentId, HexError, Sha256Hasher};
pub use store::{CasError, CasStore};

/// Hash `data` with SHA-256. Shorthand for [`Sha256Hasher`].
pub fn sha256(data: &[u8]) -> ContentId {
    Sha256Hasher.hash(data)
}
