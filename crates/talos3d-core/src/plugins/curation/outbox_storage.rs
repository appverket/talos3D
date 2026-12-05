//! Host storage adapter for the private curation incident outbox.
//!
//! The outbox logic in [`super::reporting`] is written once against
//! [`IncidentBlobStore`]. Native hosts use [`FileBlobStore`]; the browser uses
//! [`KvBlobStore`] over `localStorage` (via [`LocalStorageKv`]); tests use
//! [`MemoryBlobStore`]. A key is a host-configured logical location: an
//! absolute path for files, an opaque name for key/value backends.
//!
//! Durability is truthful: every failure (quota, disabled storage, I/O) is an
//! `Err`, so a record that could not be persisted is never reported as kept.
use std::{
    collections::BTreeMap,
    fmt::Debug,
    path::Path,
    sync::{Arc, Mutex},
};

/// Durable blob persistence for the private incident outbox and receipt archive.
pub trait IncidentBlobStore: Send + Sync + Debug {
    /// Read at most `limit + 1` bytes of the blob at `key`; `Ok(None)` if absent.
    fn read(&self, key: &Path, limit: usize) -> Result<Option<Vec<u8>>, String>;
    /// Atomically replace the blob at `key`. Must not report success unless the
    /// bytes are durable on this host.
    fn write(&self, key: &Path, bytes: &[u8]) -> Result<(), String>;
    /// Prepare the private collection (directory) that will hold `key`.
    fn ensure_collection(&self, _key: &Path) -> Result<(), String> {
        Ok(())
    }
}

/// The storage adapter appropriate for this target.
#[must_use]
pub fn platform_blob_store() -> Arc<dyn IncidentBlobStore> {
    #[cfg(not(target_arch = "wasm32"))]
    return Arc::new(FileBlobStore);
    #[cfg(target_arch = "wasm32")]
    return Arc::new(KvBlobStore::new(LocalStorageKv));
}

/// Native file-backed store: absolute paths, 0600 files, atomic replace, fsync.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, Default)]
pub struct FileBlobStore;

#[cfg(not(target_arch = "wasm32"))]
impl IncidentBlobStore for FileBlobStore {
    fn read(&self, path: &Path, limit: usize) -> Result<Option<Vec<u8>>, String> {
        use std::io::Read;
        if !path.is_absolute() {
            return Err("Private incident cache path must be absolute and host-configured".into());
        }
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("Private incident cache unavailable".into()),
        };
        let mut bytes = Vec::new();
        file.take((limit + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| "Private incident cache read failed")?;
        Ok(Some(bytes))
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> Result<(), String> {
        use std::io::Write;
        if !path.is_absolute() {
            return Err("Private incident cache must be absolute".into());
        }
        let parent = path
            .parent()
            .ok_or("Private incident cache needs parent directory")?;
        std::fs::create_dir_all(parent).map_err(|_| "Private incident directory unavailable")?;
        let temp = parent.join(format!(".pending-incidents-{}.tmp", uuid::Uuid::new_v4()));
        let result = (|| {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options
                .open(&temp)
                .map_err(|_| "Private incident write unavailable")?;
            file.write_all(bytes)
                .map_err(|_| "Private incident write failed")?;
            file.sync_all()
                .map_err(|_| "Private incident sync failed")?;
            std::fs::rename(&temp, path).map_err(|_| "Private incident replace failed")?;
            #[cfg(unix)]
            std::fs::File::open(parent)
                .and_then(|d| d.sync_all())
                .map_err(|_| "Private incident directory sync failed")?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(temp);
        }
        result
    }

    fn ensure_collection(&self, key: &Path) -> Result<(), String> {
        let directory = key.parent().ok_or("Private receipt directory required")?;
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(directory) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if std::fs::symlink_metadata(directory)
                    .map_err(|_| "Private receipt directory unavailable")?
                    .is_dir()
                {
                    Ok(())
                } else {
                    Err("Invalid private receipt directory".into())
                }
            }
            Err(_) => Err("Private receipt directory unavailable".into()),
        }
    }
}

/// A synchronous string key/value area such as `localStorage`.
pub trait StringKv: Send + Sync + Debug {
    /// Value for `key`, or `None` when absent.
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    /// Store `value`; fails on quota exhaustion or unavailable storage.
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
}

/// Blob store over any [`StringKv`]. Blobs are UTF-8 JSON, so they are stored
/// as strings under a fixed namespace prefix.
#[derive(Debug, Clone)]
pub struct KvBlobStore<K: StringKv> {
    kv: K,
}

const KV_PREFIX: &str = "talos3d.private-incidents:";

impl<K: StringKv> KvBlobStore<K> {
    /// Wrap a key/value backend.
    #[must_use]
    pub const fn new(kv: K) -> Self {
        Self { kv }
    }
    fn name(key: &Path) -> String {
        format!("{KV_PREFIX}{}", key.to_string_lossy())
    }
}

impl<K: StringKv> IncidentBlobStore for KvBlobStore<K> {
    fn read(&self, key: &Path, limit: usize) -> Result<Option<Vec<u8>>, String> {
        Ok(self.kv.get(&Self::name(key))?.map(|v| {
            let mut bytes = v.into_bytes();
            bytes.truncate(limit + 1);
            bytes
        }))
    }
    fn write(&self, key: &Path, bytes: &[u8]) -> Result<(), String> {
        let text = std::str::from_utf8(bytes).map_err(|_| "Private incident data is not text")?;
        self.kv.set(&Self::name(key), text)
    }
}

/// In-memory key/value area with an optional byte quota, for tests and for
/// hosts that deliberately have no persistence. Clones share state, which
/// models a reload: a fresh store over the same area sees prior writes.
#[derive(Debug, Clone, Default)]
pub struct MemoryKv {
    inner: Arc<Mutex<MemoryKvState>>,
}

#[derive(Debug, Default)]
struct MemoryKvState {
    values: BTreeMap<String, String>,
    quota: Option<usize>,
    unavailable: bool,
}

impl MemoryKv {
    /// Limit the total stored bytes, as a browser quota would.
    pub fn set_quota(&self, bytes: Option<usize>) {
        self.lock().quota = bytes;
    }
    /// Simulate disabled/unavailable storage (e.g. private browsing).
    pub fn set_unavailable(&self, unavailable: bool) {
        self.lock().unavailable = unavailable;
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, MemoryKvState> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl StringKv for MemoryKv {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        let state = self.lock();
        if state.unavailable {
            return Err("Private incident storage unavailable".into());
        }
        Ok(state.values.get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        let mut state = self.lock();
        if state.unavailable {
            return Err("Private incident storage unavailable".into());
        }
        if let Some(quota) = state.quota {
            let others: usize = state
                .values
                .iter()
                .filter(|(k, _)| k.as_str() != key)
                .map(|(k, v)| k.len() + v.len())
                .sum();
            if others + key.len() + value.len() > quota {
                return Err("Private incident storage quota exceeded".into());
            }
        }
        state.values.insert(key.to_owned(), value.to_owned());
        Ok(())
    }
}

/// In-memory blob store (tests and non-persistent hosts).
pub type MemoryBlobStore = KvBlobStore<MemoryKv>;

/// Browser `localStorage`. Writes surface quota errors instead of dropping data.
#[cfg(target_arch = "wasm32")]
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalStorageKv;

#[cfg(target_arch = "wasm32")]
impl LocalStorageKv {
    fn storage() -> Result<web_sys::Storage, String> {
        web_sys::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .ok_or_else(|| "Private incident storage unavailable".to_string())
    }
}

#[cfg(target_arch = "wasm32")]
impl StringKv for LocalStorageKv {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        Self::storage()?
            .get_item(key)
            .map_err(|_| "Private incident storage read failed".into())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        Self::storage()?
            .set_item(key, value)
            .map_err(|_| "Private incident storage quota exceeded or unavailable".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn memory_store_round_trips_and_survives_a_fresh_store_over_the_same_area() {
        let kv = MemoryKv::default();
        let key = PathBuf::from("talos3d/pending.json");
        KvBlobStore::new(kv.clone()).write(&key, b"{}").unwrap();
        let reloaded = KvBlobStore::new(kv);
        assert_eq!(
            reloaded.read(&key, 16).unwrap().as_deref(),
            Some(&b"{}"[..])
        );
        assert_eq!(reloaded.read(Path::new("other"), 16).unwrap(), None);
    }

    #[test]
    fn quota_and_unavailable_storage_fail_truthfully_and_keep_prior_data() {
        let kv = MemoryKv::default();
        let store = KvBlobStore::new(kv.clone());
        let key = PathBuf::from("k");
        store.write(&key, b"small").unwrap();
        kv.set_quota(Some(8));
        assert!(store.write(&key, &[b'x'; 64]).is_err());
        assert_eq!(
            store.read(&key, 64).unwrap().as_deref(),
            Some(&b"small"[..])
        );
        kv.set_unavailable(true);
        assert!(store.write(&key, b"a").is_err());
        assert!(store.read(&key, 8).is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn file_store_requires_absolute_paths_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a").join("pending.json");
        assert!(FileBlobStore.write(Path::new("relative"), b"x").is_err());
        assert_eq!(FileBlobStore.read(&path, 8).unwrap(), None);
        FileBlobStore.write(&path, b"data").unwrap();
        assert_eq!(
            FileBlobStore.read(&path, 8).unwrap().as_deref(),
            Some(&b"data"[..])
        );
    }
}
