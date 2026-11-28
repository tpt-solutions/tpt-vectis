// SPDX-License-Identifier: MIT OR Apache-2.0
//! Build cache: node key -> outputs.
//!
//! The index lives under `<root>/index/<key hex>` as one line per output:
//! `<output name>\t<object hex>`. Index entries are written atomically, like objects.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::hash::ContentId;
use crate::store::{CasError, CasStore};

/// One named output of a cached node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedOutput {
    /// Output name as declared by the node.
    pub name: String,
    /// Object holding the output bytes.
    pub id: ContentId,
}

/// Result of [`BuildCache::gc`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GcReport {
    /// Index entries removed because their key was not live.
    pub index_entries_removed: usize,
    /// Objects removed because no live index entry referenced them.
    pub objects_removed: usize,
    /// Objects kept.
    pub objects_kept: usize,
}

/// A build cache backed by a [`CasStore`].
#[derive(Debug)]
pub struct BuildCache {
    cas: CasStore,
    index_dir: PathBuf,
}

impl BuildCache {
    /// Open a cache rooted at `root`. The object store and index are created underneath it.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, CasError> {
        let root = root.into();
        let cas = CasStore::open(root.join("cas"))?;
        let index_dir = root.join("index");
        fs::create_dir_all(&index_dir).map_err(|source| CasError::Io {
            path: index_dir.clone(),
            source,
        })?;
        Ok(Self { cas, index_dir })
    }

    /// The underlying object store.
    pub fn store(&self) -> &CasStore {
        &self.cas
    }

    fn index_path(&self, key: &ContentId) -> PathBuf {
        self.index_dir.join(key.to_hex())
    }

    /// Outputs recorded for `key`, if any.
    pub fn lookup(&self, key: &ContentId) -> Result<Option<Vec<CachedOutput>>, CasError> {
        let path = self.index_path(key);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(CasError::Io { path, source }),
        };
        let mut outputs = Vec::new();
        for line in text.lines() {
            let (name, hex) = line.split_once('\t').ok_or_else(|| {
                CasError::UnexpectedEntry(format!("bad index line in {}", path.display()))
            })?;
            let id = ContentId::from_hex(hex).map_err(|_| {
                CasError::UnexpectedEntry(format!("bad hash in {}", path.display()))
            })?;
            outputs.push(CachedOutput {
                name: name.to_owned(),
                id,
            });
        }
        Ok(Some(outputs))
    }

    /// Store output bytes and record them under `key`. Returns the recorded outputs in order.
    pub fn store_outputs(
        &self,
        key: &ContentId,
        outputs: &[(String, Vec<u8>)],
    ) -> Result<Vec<CachedOutput>, CasError> {
        let mut recorded = Vec::with_capacity(outputs.len());
        let mut text = String::new();
        for (name, data) in outputs {
            assert!(
                !name.contains(['\t', '\n']),
                "output names must not contain tabs or newlines"
            );
            let id = self.cas.put(data)?;
            text.push_str(name);
            text.push('\t');
            text.push_str(&id.to_hex());
            text.push('\n');
            recorded.push(CachedOutput {
                name: name.clone(),
                id,
            });
        }
        let final_path = self.index_path(key);
        let tmp_path = final_path.with_extension("part");
        let write = || -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(&tmp_path, &final_path)
        };
        write().map_err(|source| CasError::Io {
            path: final_path,
            source,
        })?;
        Ok(recorded)
    }

    /// Read the bytes of a cached output object.
    pub fn restore(&self, output: &CachedOutput) -> Result<Vec<u8>, CasError> {
        match self.cas.get(&output.id)? {
            Some(bytes) => Ok(bytes),
            None => Err(CasError::Corrupt(output.id)),
        }
    }

    /// Mark-and-sweep. Keep index entries whose key is in `live_keys`, keep objects that
    /// those entries reference, and delete everything else.
    pub fn gc(&self, live_keys: &BTreeSet<ContentId>) -> Result<GcReport, CasError> {
        let mut report = GcReport::default();
        let mut referenced = BTreeSet::new();

        for entry in list_dir(&self.index_dir)? {
            let name = entry.file_name().to_string_lossy().into_owned();
            let key = ContentId::from_hex(&name).ok();
            let live = key.is_some_and(|k| live_keys.contains(&k));
            if live {
                if let Some(outputs) = self.lookup(&key.expect("checked above"))? {
                    referenced.extend(outputs.into_iter().map(|o| o.id));
                }
            } else {
                remove_file(&entry.path())?;
                report.index_entries_removed += 1;
            }
        }

        for id in self.cas.all_ids()? {
            if referenced.contains(&id) {
                report.objects_kept += 1;
            } else if self.cas.remove(&id)? {
                report.objects_removed += 1;
            }
        }
        Ok(report)
    }
}

fn list_dir(path: &Path) -> Result<Vec<fs::DirEntry>, CasError> {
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
    Ok(out)
}

fn remove_file(path: &Path) -> Result<(), CasError> {
    fs::remove_file(path).map_err(|source| CasError::Io {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::{ContentHasher, Sha256Hasher};

    #[test]
    fn store_lookup_restore_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let cache = BuildCache::open(dir.path()).unwrap();
        let key = Sha256Hasher.hash(b"node-key");
        assert!(cache.lookup(&key).unwrap().is_none());

        let stored = cache
            .store_outputs(&key, &[("out".into(), b"payload".to_vec())])
            .unwrap();
        let found = cache.lookup(&key).unwrap().unwrap();
        assert_eq!(found, stored);
        assert_eq!(cache.restore(&found[0]).unwrap(), b"payload");
    }

    #[test]
    fn gc_keeps_live_entries_and_sweeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let cache = BuildCache::open(dir.path()).unwrap();
        let live = Sha256Hasher.hash(b"live");
        let dead = Sha256Hasher.hash(b"dead");
        cache
            .store_outputs(&live, &[("o".into(), b"keep".to_vec())])
            .unwrap();
        cache
            .store_outputs(&dead, &[("o".into(), b"drop".to_vec())])
            .unwrap();
        // An orphan object not referenced by any index entry.
        cache.store().put(b"orphan").unwrap();

        let mut roots = BTreeSet::new();
        roots.insert(live);
        let report = cache.gc(&roots).unwrap();

        assert_eq!(report.index_entries_removed, 1);
        assert_eq!(report.objects_removed, 2, "dead output and orphan");
        assert_eq!(report.objects_kept, 1);
        assert!(cache.lookup(&live).unwrap().is_some());
        assert!(cache.lookup(&dead).unwrap().is_none());
    }
}
