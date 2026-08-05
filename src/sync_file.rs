use crate::config::get_hostname;
use crate::models::{Machine, Package, PackageState, ScannedPackage, SyncFile, SYNC_FORMAT_VERSION};
use chrono::Utc;
use std::fs;
use uuid::Uuid;

pub use crate::sync_store::{load_sync_file, save_sync_file, FileSyncStore, SyncStore};

pub fn detect_os() -> String {
    if let Ok(text) = fs::read_to_string("/etc/os-release") {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("PRETTY_NAME=") {
                return rest.trim_matches('"').to_string();
            }
        }
    }
    "Linux".to_string()
}

/// Merge a local scan into the shared sync file for this machine.
pub fn merge_scan(
    sync: &mut SyncFile,
    machine_id: Uuid,
    machine_name: &str,
    scanned: &[ScannedPackage],
) {
    let now = Utc::now();
    let hostname = get_hostname().unwrap_or_else(|| "unknown".to_string());

    sync.version = SYNC_FORMAT_VERSION;
    sync.machines.insert(
        machine_id,
        Machine {
            id: machine_id,
            name: machine_name.to_string(),
            hostname,
            os: detect_os(),
            last_scan: now,
        },
    );

    let scanned_keys: std::collections::HashSet<String> = scanned
        .iter()
        .map(|p| Package::make_key(p.manager, &p.name))
        .collect();

    // Drop this machine's state for packages no longer installed locally.
    for pkg in sync.packages.values_mut() {
        if !scanned_keys.contains(&pkg.key) {
            pkg.states.remove(&machine_id);
        }
    }

    for item in scanned {
        let key = Package::make_key(item.manager, &item.name);
        let entry = sync.packages.entry(key.clone()).or_insert_with(|| {
            // Discovering machine acknowledges immediately so "New" is for other machines.
            let mut acknowledged_by = std::collections::HashSet::new();
            acknowledged_by.insert(machine_id);
            Package {
                key: key.clone(),
                name: item.name.clone(),
                display_name: sanitize_display_name(&item.name, item.display_name.clone()),
                manager: item.manager,
                kind: item.kind,
                homepage: item.homepage.clone(),
                first_seen_at: now,
                states: Default::default(),
                acknowledged_by,
                ignored_by: Default::default(),
                ignored_globally: false,
                favorite: false,
                notes: String::new(),
            }
        });

        // Refresh classification on each scan (heuristics may improve).
        entry.kind = item.kind;
        if let Some(display_name) = sanitize_display_name(&item.name, item.display_name.clone()) {
            entry.display_name = Some(display_name);
        }
        let homepage_usable = entry
            .homepage
            .as_deref()
            .is_some_and(crate::install::url_is_usable);
        if !homepage_usable {
            if let Some(homepage) = &item.homepage {
                if crate::install::url_is_usable(homepage) {
                    entry.homepage = Some(homepage.clone());
                }
            }
        }

        let prev = entry.states.get(&machine_id);
        let updated_at = match prev {
            Some(prev) if prev.version != item.version => item.updated_at.or(Some(now)),
            Some(prev) => item.updated_at.or(prev.updated_at),
            None => item.updated_at,
        };
        // Keep the earliest known install time; never invent one during scan merge.
        let installed_at = match (prev.and_then(|p| p.installed_at), item.installed_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        entry.states.insert(
            machine_id,
            PackageState {
                version: item.version.clone(),
                installed_at,
                updated_at,
                last_seen: now,
            },
        );
    }

    // Remove packages that no machine has anymore.
    sync.packages.retain(|_, pkg| !pkg.states.is_empty());
}

/// Record that the user started an install/update via LuxSync.
///
/// Updates timestamps when the package is already present locally. Returns
/// `true` if state was updated; `false` if the package is not installed here yet
/// (caller may stash a pending timestamp until the next scan).
pub fn mark_install_action(sync: &mut SyncFile, package_key: &str, machine_id: Uuid) -> bool {
    let now = Utc::now();
    let Some(pkg) = sync.packages.get_mut(package_key) else {
        return false;
    };
    let Some(state) = pkg.states.get_mut(&machine_id) else {
        return false;
    };
    if state.installed_at.is_none() {
        state.installed_at = Some(now);
    }
    state.updated_at = Some(now);
    state.last_seen = now;
    true
}

pub fn acknowledge_package(sync: &mut SyncFile, package_key: &str, machine_id: Uuid) {
    if let Some(pkg) = sync.packages.get_mut(package_key) {
        pkg.acknowledged_by.insert(machine_id);
        pkg.ignored_by.remove(&machine_id);
    }
}

pub fn ignore_package_here(sync: &mut SyncFile, package_key: &str, machine_id: Uuid) {
    if let Some(pkg) = sync.packages.get_mut(package_key) {
        pkg.ignored_by.insert(machine_id);
        pkg.acknowledged_by.insert(machine_id);
    }
}

pub fn ignore_package_globally(sync: &mut SyncFile, package_key: &str, machine_id: Uuid) {
    if let Some(pkg) = sync.packages.get_mut(package_key) {
        pkg.ignored_globally = true;
        pkg.ignored_by.insert(machine_id);
        pkg.acknowledged_by.insert(machine_id);
    }
}

pub fn unignore_package(sync: &mut SyncFile, package_key: &str, machine_id: Uuid) {
    if let Some(pkg) = sync.packages.get_mut(package_key) {
        pkg.ignored_by.remove(&machine_id);
        pkg.ignored_globally = false;
    }
}

pub fn set_package_notes(sync: &mut SyncFile, package_key: &str, notes: String) {
    if let Some(pkg) = sync.packages.get_mut(package_key) {
        pkg.notes = notes;
    }
}

pub fn set_package_favorite(sync: &mut SyncFile, package_key: &str, favorite: bool) {
    if let Some(pkg) = sync.packages.get_mut(package_key) {
        pkg.favorite = favorite;
    }
}

/// Back-compat alias used by older call sites.
pub fn ignore_package(sync: &mut SyncFile, package_key: &str, machine_id: Uuid) {
    ignore_package_here(sync, package_key, machine_id);
}

fn sanitize_display_name(package_name: &str, display_name: Option<String>) -> Option<String> {
    let trimmed = display_name?.trim().to_string();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(package_name) {
        None
    } else {
        Some(trimmed)
    }
}
