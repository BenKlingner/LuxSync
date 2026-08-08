use crate::config::get_hostname;
use crate::models::{
    Machine, Package, PackageKind, PackageState, ScannedPackage, SyncFile, SYNC_FORMAT_VERSION,
};
use chrono::Utc;
use std::collections::{HashMap, HashSet};
use std::fs;
use uuid::Uuid;

pub use crate::sync_store::{load_sync_file, save_sync_file, FileSyncStore, SyncStore};

/// Marker inserted when local and remote both changed the same notes field.
pub const NOTES_CONFLICT_HEADER_LOCAL: &str = "<<<<<<< Local";
pub const NOTES_CONFLICT_HEADER_REMOTE: &str = ">>>>>>> Remote";
pub const NOTES_CONFLICT_SEPARATOR: &str = "=======";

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
        // Anything installed here is acknowledged so it does not sit in New.
        entry.acknowledged_by.insert(machine_id);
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

/// Three-way merge of sync documents for multi-writer conflict recovery.
///
/// `base` is the last successfully synced document on this machine. Shared fields
/// (notes, favorite, ignore) use change-from-base rules; per-machine package
/// states honor deletions from either side.
pub fn merge_sync_documents(base: &SyncFile, local: &SyncFile, remote: &SyncFile) -> SyncFile {
    let mut out = SyncFile {
        version: local
            .version
            .max(remote.version)
            .max(base.version)
            .max(SYNC_FORMAT_VERSION),
        machines: HashMap::new(),
        packages: HashMap::new(),
    };

    let machine_ids: HashSet<Uuid> = base
        .machines
        .keys()
        .chain(local.machines.keys())
        .chain(remote.machines.keys())
        .copied()
        .collect();
    for id in machine_ids {
        let l = local.machines.get(&id);
        let r = remote.machines.get(&id);
        let chosen = match (l, r) {
            (Some(l), Some(r)) => {
                if l.last_scan >= r.last_scan {
                    Some(l.clone())
                } else {
                    Some(r.clone())
                }
            }
            (Some(l), None) => Some(l.clone()),
            (None, Some(r)) => Some(r.clone()),
            (None, None) => base.machines.get(&id).cloned(),
        };
        if let Some(machine) = chosen {
            out.machines.insert(id, machine);
        }
    }

    let package_keys: HashSet<String> = base
        .packages
        .keys()
        .chain(local.packages.keys())
        .chain(remote.packages.keys())
        .cloned()
        .collect();
    for key in package_keys {
        if let Some(pkg) = merge_package(
            base.packages.get(&key),
            local.packages.get(&key),
            remote.packages.get(&key),
        ) {
            out.packages.insert(key, pkg);
        }
    }

    out
}

fn merge_package(
    base: Option<&Package>,
    local: Option<&Package>,
    remote: Option<&Package>,
) -> Option<Package> {
    if local.is_none() && remote.is_none() {
        return None;
    }

    let template = local.or(remote).or(base)?;
    let mut states = HashMap::new();
    let state_ids: HashSet<Uuid> = base
        .map(|p| p.states.keys())
        .into_iter()
        .flatten()
        .chain(local.map(|p| p.states.keys()).into_iter().flatten())
        .chain(remote.map(|p| p.states.keys()).into_iter().flatten())
        .copied()
        .collect();

    for id in state_ids {
        let b = base.and_then(|p| p.states.get(&id));
        let l = local.and_then(|p| p.states.get(&id));
        let r = remote.and_then(|p| p.states.get(&id));
        let chosen = match (b, l, r) {
            (_, Some(l), Some(r)) => Some(if l.last_seen >= r.last_seen {
                l.clone()
            } else {
                r.clone()
            }),
            (Some(_), None, Some(_)) => None, // local deleted
            (Some(_), Some(_), None) => None, // remote deleted
            (Some(_), None, None) => None,
            (None, Some(l), None) => Some(l.clone()),
            (None, None, Some(r)) => Some(r.clone()),
            (None, None, None) => None,
        };
        if let Some(state) = chosen {
            states.insert(id, state);
        }
    }

    if states.is_empty() {
        return None;
    }

    let base_favorite = base.map(|p| p.favorite).unwrap_or(false);
    let local_favorite = local.map(|p| p.favorite).unwrap_or(base_favorite);
    let remote_favorite = remote.map(|p| p.favorite).unwrap_or(base_favorite);

    let base_ignored = base.map(|p| p.ignored_globally).unwrap_or(false);
    let local_ignored = local.map(|p| p.ignored_globally).unwrap_or(base_ignored);
    let remote_ignored = remote.map(|p| p.ignored_globally).unwrap_or(base_ignored);

    let base_notes = base.map(|p| p.notes.as_str()).unwrap_or("");
    let local_notes = local.map(|p| p.notes.as_str()).unwrap_or(base_notes);
    let remote_notes = remote.map(|p| p.notes.as_str()).unwrap_or(base_notes);

    let mut acknowledged_by = HashSet::new();
    if let Some(p) = local {
        acknowledged_by.extend(p.acknowledged_by.iter().copied());
    }
    if let Some(p) = remote {
        acknowledged_by.extend(p.acknowledged_by.iter().copied());
    }

    let mut ignored_by = HashSet::new();
    if let Some(p) = local {
        ignored_by.extend(p.ignored_by.iter().copied());
    }
    if let Some(p) = remote {
        ignored_by.extend(p.ignored_by.iter().copied());
    }

    let first_seen_at = match (local, remote) {
        (Some(l), Some(r)) => l.first_seen_at.min(r.first_seen_at),
        (Some(l), None) => l.first_seen_at,
        (None, Some(r)) => r.first_seen_at,
        (None, None) => template.first_seen_at,
    };

    Some(Package {
        key: template.key.clone(),
        name: template.name.clone(),
        display_name: merge_display_name(base, local, remote, &template.name),
        manager: template.manager,
        kind: merge_kind(local, remote, template.kind),
        homepage: merge_homepage(base, local, remote),
        first_seen_at,
        states,
        acknowledged_by,
        ignored_by,
        ignored_globally: merge_bool(base_ignored, local_ignored, remote_ignored),
        favorite: merge_bool(base_favorite, local_favorite, remote_favorite),
        notes: merge_notes(base_notes, local_notes, remote_notes),
    })
}

fn merge_bool(base: bool, local: bool, remote: bool) -> bool {
    let local_changed = local != base;
    let remote_changed = remote != base;
    match (local_changed, remote_changed) {
        (false, false) => base,
        (true, false) => local,
        (false, true) => remote,
        (true, true) => {
            if local == remote {
                local
            } else {
                // Prefer true so intentional star/ignore is not dropped.
                true
            }
        }
    }
}

fn merge_notes(base: &str, local: &str, remote: &str) -> String {
    let local_changed = local != base;
    let remote_changed = remote != base;
    match (local_changed, remote_changed) {
        (false, false) => base.to_string(),
        (true, false) => local.to_string(),
        (false, true) => remote.to_string(),
        (true, true) => {
            if local == remote {
                local.to_string()
            } else {
                format!(
                    "{NOTES_CONFLICT_HEADER_LOCAL}\n{local}\n{NOTES_CONFLICT_SEPARATOR}\n{remote}\n{NOTES_CONFLICT_HEADER_REMOTE}"
                )
            }
        }
    }
}

fn merge_display_name(
    base: Option<&Package>,
    local: Option<&Package>,
    remote: Option<&Package>,
    package_name: &str,
) -> Option<String> {
    for side in [local, remote, base] {
        if let Some(name) = side.and_then(|p| p.display_name.clone()) {
            if let Some(clean) = sanitize_display_name(package_name, Some(name)) {
                return Some(clean);
            }
        }
    }
    None
}

fn merge_homepage(
    base: Option<&Package>,
    local: Option<&Package>,
    remote: Option<&Package>,
) -> Option<String> {
    for side in [local, remote, base] {
        if let Some(url) = side.and_then(|p| p.homepage.as_deref()) {
            if crate::install::url_is_usable(url) {
                return Some(url.to_string());
            }
        }
    }
    local
        .and_then(|p| p.homepage.clone())
        .or_else(|| remote.and_then(|p| p.homepage.clone()))
        .or_else(|| base.and_then(|p| p.homepage.clone()))
}

fn merge_kind(
    local: Option<&Package>,
    remote: Option<&Package>,
    fallback: PackageKind,
) -> PackageKind {
    match (local.map(|p| p.kind), remote.map(|p| p.kind)) {
        (Some(l), Some(r)) if l == r => l,
        (Some(l), Some(r)) => {
            if l != PackageKind::Other {
                l
            } else {
                r
            }
        }
        (Some(l), None) => l,
        (None, Some(r)) => r,
        (None, None) => fallback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::PackageManager;
    use chrono::{TimeZone, Utc};

    fn ts(secs: i64) -> chrono::DateTime<Utc> {
        Utc.timestamp_opt(secs, 0).unwrap()
    }

    fn pkg(key: &str, notes: &str, favorite: bool) -> Package {
        Package {
            key: key.to_string(),
            name: key.split(':').nth(1).unwrap_or(key).to_string(),
            display_name: None,
            manager: PackageManager::Apt,
            kind: PackageKind::Application,
            homepage: None,
            first_seen_at: ts(1_000),
            states: HashMap::new(),
            acknowledged_by: HashSet::new(),
            ignored_by: HashSet::new(),
            ignored_globally: false,
            favorite,
            notes: notes.to_string(),
        }
    }

    fn with_state(mut p: Package, machine: Uuid, last_seen: i64) -> Package {
        p.states.insert(
            machine,
            PackageState {
                version: "1.0".into(),
                installed_at: None,
                updated_at: None,
                last_seen: ts(last_seen),
            },
        );
        p
    }

    #[test]
    fn notes_one_side_edit_wins() {
        let machine = Uuid::new_v4();
        let base_pkg = with_state(pkg("apt:foo", "base", false), machine, 10);
        let mut local_pkg = base_pkg.clone();
        local_pkg.notes = "local edit".into();
        let remote_pkg = base_pkg.clone();

        let base = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), base_pkg)]),
        };
        let local = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), local_pkg)]),
        };
        let remote = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), remote_pkg)]),
        };

        let merged = merge_sync_documents(&base, &local, &remote);
        assert_eq!(merged.packages["apt:foo"].notes, "local edit");
    }

    #[test]
    fn notes_both_sides_conflict_marker() {
        let machine = Uuid::new_v4();
        let base_pkg = with_state(pkg("apt:foo", "base", false), machine, 10);
        let mut local_pkg = base_pkg.clone();
        local_pkg.notes = "from A".into();
        let mut remote_pkg = base_pkg.clone();
        remote_pkg.notes = "from B".into();

        let base = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), base_pkg)]),
        };
        let local = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), local_pkg)]),
        };
        let remote = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), remote_pkg)]),
        };

        let notes = &merge_sync_documents(&base, &local, &remote).packages["apt:foo"].notes;
        assert!(notes.contains(NOTES_CONFLICT_HEADER_LOCAL));
        assert!(notes.contains("from A"));
        assert!(notes.contains("from B"));
        assert!(notes.contains(NOTES_CONFLICT_HEADER_REMOTE));
    }

    #[test]
    fn package_states_union_per_machine() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let base_pkg = with_state(pkg("apt:foo", "", false), a, 10);
        let local_pkg = with_state(base_pkg.clone(), b, 20);
        let remote_pkg = with_state(base_pkg.clone(), a, 15);

        let base = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), base_pkg)]),
        };
        let local = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), local_pkg)]),
        };
        let remote = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), remote_pkg)]),
        };

        let merged = merge_sync_documents(&base, &local, &remote);
        let states = &merged.packages["apt:foo"].states;
        assert!(states.contains_key(&a));
        assert!(states.contains_key(&b));
        assert_eq!(states[&a].last_seen, ts(15));
    }

    #[test]
    fn favorite_one_side_flip() {
        let machine = Uuid::new_v4();
        let base_pkg = with_state(pkg("apt:foo", "", false), machine, 10);
        let mut local_pkg = base_pkg.clone();
        local_pkg.favorite = true;
        let remote_pkg = base_pkg.clone();

        let base = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), base_pkg)]),
        };
        let local = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), local_pkg)]),
        };
        let remote = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), remote_pkg)]),
        };

        assert!(merge_sync_documents(&base, &local, &remote).packages["apt:foo"].favorite);
    }

    #[test]
    fn local_state_deletion_is_honored() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let mut base_pkg = with_state(pkg("apt:foo", "", false), a, 10);
        base_pkg = with_state(base_pkg, b, 10);
        let mut local_pkg = base_pkg.clone();
        local_pkg.states.remove(&a); // A uninstalled
        let remote_pkg = base_pkg.clone();

        let base = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), base_pkg)]),
        };
        let local = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), local_pkg)]),
        };
        let remote = SyncFile {
            version: 1,
            machines: HashMap::new(),
            packages: HashMap::from([("apt:foo".into(), remote_pkg)]),
        };

        let states = &merge_sync_documents(&base, &local, &remote).packages["apt:foo"].states;
        assert!(!states.contains_key(&a));
        assert!(states.contains_key(&b));
    }
}
