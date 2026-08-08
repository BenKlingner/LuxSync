use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub const SYNC_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackageManager {
    Apt,
    Snap,
    Flatpak,
}

impl PackageManager {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Apt => "apt",
            Self::Snap => "snap",
            Self::Flatpak => "flatpak",
        }
    }
}

impl std::fmt::Display for PackageManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PackageKind {
    Application,
    System,
    Library,
    #[default]
    Other,
}

impl PackageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Application => "application",
            Self::System => "system",
            Self::Library => "library",
            Self::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Application => "Applications",
            Self::System => "System",
            Self::Library => "Libraries",
            Self::Other => "Other",
        }
    }
}

impl std::fmt::Display for PackageKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Machine {
    pub id: Uuid,
    /// User-chosen display name.
    pub name: String,
    pub hostname: String,
    pub os: String,
    pub last_scan: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageState {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
    pub last_seen: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Package {
    /// Stable key, e.g. `apt:firefox` or `flatpak:org.mozilla.firefox`.
    pub key: String,
    pub name: String,
    /// Human-readable title when available (desktop Name, Flatpak name, etc.).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub manager: PackageManager,
    #[serde(default)]
    pub kind: PackageKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// When this package first appeared in the shared sync file.
    pub first_seen_at: DateTime<Utc>,
    /// Per-machine install state, keyed by machine UUID.
    #[serde(default)]
    pub states: HashMap<Uuid, PackageState>,
    /// Machines that have acknowledged this package (clears "new").
    #[serde(default)]
    pub acknowledged_by: HashSet<Uuid>,
    /// Machines that chose to ignore this package locally.
    #[serde(default)]
    pub ignored_by: HashSet<Uuid>,
    /// When true, every machine treats this package as ignored.
    #[serde(default)]
    pub ignored_globally: bool,
    /// Starred/favorited in the shared sync file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
    /// Shared notes (Markdown). Visible on all machines via the sync file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
}

impl Package {
    pub fn make_key(manager: PackageManager, name: &str) -> String {
        format!("{}:{}", manager.as_str(), name)
    }

    pub fn is_ignored_on(&self, machine_id: Uuid) -> bool {
        self.ignored_globally || self.ignored_by.contains(&machine_id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncFile {
    pub version: u32,
    #[serde(default)]
    pub machines: HashMap<Uuid, Machine>,
    #[serde(default)]
    pub packages: HashMap<String, Package>,
}

impl Default for SyncFile {
    fn default() -> Self {
        Self {
            version: SYNC_FORMAT_VERSION,
            machines: HashMap::new(),
            packages: HashMap::new(),
        }
    }
}

/// Result of scanning the local system (before merge into SyncFile).
#[derive(Debug, Clone)]
pub struct ScannedPackage {
    pub name: String,
    pub display_name: Option<String>,
    pub manager: PackageManager,
    pub kind: PackageKind,
    pub version: String,
    pub homepage: Option<String>,
    pub installed_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageStatus {
    /// First seen since this machine last opened LuxSync (and not acknowledged).
    New,
    /// Present on other machines, not installed here (and not ignored / not New).
    Missing,
    /// Installed here, but another machine has a newer version.
    UpdateAvailable,
    /// Installed here and present in the sync file.
    Installed,
    /// Hidden via local or global ignore.
    Ignored,
}

#[derive(Debug, Clone)]
pub struct DiffEntry {
    pub key: String,
    pub name: String,
    pub display_name: Option<String>,
    pub manager: PackageManager,
    pub kind: PackageKind,
    pub status: PackageStatus,
    pub local_version: Option<String>,
    pub newest_version: Option<String>,
    pub newest_machine_name: Option<String>,
    pub homepage: Option<String>,
    pub machine_count: usize,
    pub notes: String,
    pub ignored_globally: bool,
    pub favorite: bool,
    /// Last install/update time on this machine, when known.
    pub installed_at: Option<DateTime<Utc>>,
}

impl DiffEntry {
    /// Prefer human-readable title when present.
    pub fn display_title(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.name)
    }

    /// Compact label for the package row, e.g. `Installed 2024-03-12`.
    pub fn installed_on_label(&self) -> Option<String> {
        self.installed_at
            .map(|at| format!("Installed {}", at.format("%Y-%m-%d")))
    }
}
