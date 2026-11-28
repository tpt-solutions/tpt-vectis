// SPDX-License-Identifier: MIT OR Apache-2.0
//! On-disk content-addressed object store.
//!
//! Layout: `<root>/objects/<first 2 hex>/<remaining 62 hex>`, plus `<root>/tmp/` for
//! in-flight writes. A write goes to a unique temp file, is fsynced, and is then renamed
//! into place. Readers never observe partial objects. Reads re-hash the data, so a
//! corrupted object is an error rather than silent bad input.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::hash::{ContentHasher, ContentId, Sha256Hasher};

/// Errors from the object store.
#[derive(Debug, thiserror::Error)]
pub enum CasError {
    /// Filesystem failure.
    #[error("CAS I/O error at {}: {source}", path.display())]
    Io {
        /// Path involved.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },
    /// Stored bytes no longer hash to their name.
    #[error("object {0} is corrupt: contents do not match its hash")]
    Corrupt(ContentId),
    /// A directory entry under `objects/` has an unexpected name.
    #[error("unexpected entry in object store: {0}")]
    UnexpectedEntry(String),
}

/// Content-addressed object store on the local filesystem.
#[derive(Debug)]
pub struct CasStore {
    root: PathBuf,
    counter: AtomicU64,
}

impl CasStore {
    /// Open (and create if needed) a store rooted at `root`.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, CasError> {
        let root = root.into();
        for dir in [root.join("objects"), root.join("tmp")] {
            fs::create_dir_all(&dir).map_err(|source| CasError::Io {
                path: dir.clone(),
                source,
            })?;
        }
        Ok(Self {
            root,
            counter: AtomicU64::new(0),
        })
    }

    /// The store root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Path where `id` lives (whether or not it exists).
    pub fn object_path(&self, id: &ContentId) -> PathBuf {
        let hex = id.to_hex();
        self.root.join("objects").join(&hex[..2]).join(&hex[2..])
    }

    /// Whether an object with this id is present.
    pub fn has(&self, id: &ContentId) -> bool {
        self.object_path(id).is_file()
    }

    /// Store `data` and return its id. Storing identical bytes twice is a no-op.
    pub fn put(&self, data: &[u8]) -> Result<ContentId, CasError> {
        let id = Sha256Hasher.hash(data);
        let final_path = self.object_path(&id);
        if final_path.is_file() {
            return Ok(id);
        }
        let parent = final_path.parent().expect("object path has a parent");
        fs::create_dir_all(parent).map_err(|source| CasError::Io {
            path: parent.to_path_buf(),
            source,
        })?;

        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        let tmp_path = self.root.join("tmp").join(format!(
            "{}-{}-{}.part",
            std::process::id(),
            n,
            id.to_hex()
        ));
        let write = || -> std::io::Result<()> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(data)?;
            file.sync_all()?;
            fs::rename(&tmp_path, &final_path)
        };
        match write() {
            Ok(()) => Ok(id),
            Err(source) => {
                let _ = fs::remove_file(&tmp_path);
                // Another writer may have stored the same object concurrently. That is success.
                if final_path.is_file() {
                    Ok(id)
                } else {
                    Err(CasError::Io {
                        path: final_path,
                        source,
                    })
                }
            }
        }
    }

    /// Read and verify an object. `Ok(None)` means it is absent.
    pub fn get(&self, id: &ContentId) -> Result<Option<Vec<u8>>, CasError> {
        let path = self.object_path(id);
        let data = match fs::read(&path) {
            Ok(data) => data,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(CasError::Io { path, source }),
        };
        if Sha256Hasher.hash(&data) != *id {
            return Err(CasError::Corrupt(*id));
        }
        Ok(Some(data))
    }

    /// Delete an object if present. Used by garbage collection.
    pub fn remove(&self, id: &ContentId) -> Result<bool, CasError> {
        let path = self.object_path(id);
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(source) => Err(CasError::Io { path, source }),
        }
    }

    /// Every object id currently stored.
    pub fn all_ids(&self) -> Result<Vec<ContentId>, CasError> {
        let objects = self.root.join("objects");
        let mut ids = Vec::new();
        for shard in read_dir(&objects)? {
            let shard_name = shard.file_name().to_string_lossy().into_owned();
            if shard.path().is_file() {
                return Err(CasError::UnexpectedEntry(shard_name));
            }
            for entry in read_dir(&shard.path())? {
                let name = entry.file_name().to_string_lossy().into_owned();
                let full = format!("{shard_name}{name}");
                let id = ContentId::from_hex(&full)
                    .map_err(|_| CasError::UnexpectedEntry(full.clone()))?;
                ids.push(id);
            }
        }
        ids.sort();
        Ok(ids)
    }
}

fn read_dir(path: &Path) -> Result<Vec<fs::DirEntry>, CasError> {
    let entries = fs::read_dir(path).map_err(|source| CasError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut out = Vec::new();
    for entry in entries {
        out.push(entry.map_err(|source| CasError::Io {
            path: path.to_path_buf(),
            source,
        })?);
    }
    out.sort_by_key(fs::DirEntry::file_name);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_get_has_remove() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path()).unwrap();
        let id = cas.put(b"hello").unwrap();
        assert!(cas.has(&id));
        assert_eq!(cas.get(&id).unwrap().as_deref(), Some(&b"hello"[..]));
        assert_eq!(cas.put(b"hello").unwrap(), id, "idempotent put");
        assert!(cas.remove(&id).unwrap());
        assert!(!cas.has(&id));
        assert_eq!(cas.get(&id).unwrap(), None);
        assert!(!cas.remove(&id).unwrap());
    }

    #[test]
    fn corruption_is_detected_on_read() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path()).unwrap();
        let id = cas.put(b"original").unwrap();
        fs::write(cas.object_path(&id), b"tampered").unwrap();
        assert!(matches!(cas.get(&id), Err(CasError::Corrupt(bad)) if bad == id));
    }

    #[test]
    fn all_ids_lists_every_object_sorted() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path()).unwrap();
        let a = cas.put(b"a").unwrap();
        let b = cas.put(b"b").unwrap();
        let mut expected = vec![a, b];
        expected.sort();
        assert_eq!(cas.all_ids().unwrap(), expected);
    }
}
