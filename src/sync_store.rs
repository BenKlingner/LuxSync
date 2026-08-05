//! Pluggable sync backends.
//!
//! The open-source build ships [`FileSyncStore`] (shared JSON on disk).
//! LuxSync Cloud registers a [`CloudBackend`] at process start so the same GUI
//! can use hosted sync without proprietary code living in this repository.

use crate::models::{SyncFile, SYNC_FORMAT_VERSION};
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// Load and persist a [`SyncFile`].
pub trait SyncStore: Send {
    fn load(&self) -> Result<SyncFile>;
    fn save(&self, sync: &SyncFile) -> Result<()>;
}

/// File-backed store used by the open-source build.
#[derive(Debug, Clone)]
pub struct FileSyncStore {
    path: PathBuf,
}

impl FileSyncStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl SyncStore for FileSyncStore {
    fn load(&self) -> Result<SyncFile> {
        load_sync_file(&self.path)
    }

    fn save(&self, sync: &SyncFile) -> Result<()> {
        save_sync_file(&self.path, sync)
    }
}

/// Optional commercial cloud integration installed by LuxSync Cloud builds.
pub trait CloudBackend: Send + Sync {
    /// Whether this build has a usable cloud implementation (signed-in optional).
    fn is_available(&self) -> bool;

    /// Whether the user currently has an active cloud entitlement.
    fn has_entitlement(&self) -> bool;

    /// Open the sign-in flow (typically a system browser).
    fn sign_in(&self) -> Result<()>;

    /// Sign out and clear local session material.
    fn sign_out(&self) -> Result<()>;

    /// Return a store for the user's cloud sync document.
    fn open_store(&self) -> Result<Box<dyn SyncStore>>;
}

static CLOUD_BACKEND: OnceLock<Arc<dyn CloudBackend>> = OnceLock::new();

/// Register the LuxSync Cloud backend. Intended to be called once from the
/// private Pro binary before launching the GUI/CLI.
pub fn register_cloud_backend(backend: Arc<dyn CloudBackend>) {
    let _ = CLOUD_BACKEND.set(backend);
}

/// Cloud backend registered by a LuxSync Cloud build, if any.
pub fn cloud_backend() -> Option<Arc<dyn CloudBackend>> {
    CLOUD_BACKEND.get().cloned()
}

/// `true` when a cloud backend is registered and reports itself available.
pub fn cloud_sync_supported() -> bool {
    cloud_backend().is_some_and(|b| b.is_available())
}

/// Load a sync file from disk (convenience wrapper around [`FileSyncStore`]).
pub fn load_sync_file(path: &Path) -> Result<SyncFile> {
    if !path.exists() {
        return Ok(SyncFile::default());
    }
    let text = fs::read_to_string(path)
        .with_context(|| format!("failed to read sync file {}", path.display()))?;
    if text.trim().is_empty() {
        return Ok(SyncFile::default());
    }
    let sync: SyncFile = serde_json::from_str(&text)
        .with_context(|| format!("failed to parse sync file {}", path.display()))?;
    if sync.version > SYNC_FORMAT_VERSION {
        bail!(
            "sync file version {} is newer than this LuxSync build supports ({})",
            sync.version,
            SYNC_FORMAT_VERSION
        );
    }
    Ok(sync)
}

/// Save a sync file to disk (convenience wrapper around [`FileSyncStore`]).
pub fn save_sync_file(path: &Path, sync: &SyncFile) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
    }
    let text = serde_json::to_string_pretty(sync)?;
    fs::write(path, text + "\n")
        .with_context(|| format!("failed to write sync file {}", path.display()))?;
    Ok(())
}
