use crate::kind;
use crate::models::{
    DiffEntry, Package, PackageKind, PackageManager, PackageStatus, SyncFile,
};
use std::cmp::Ordering;
use std::process::Command;
use uuid::Uuid;

pub fn build_diff(sync: &SyncFile, machine_id: Uuid) -> Vec<DiffEntry> {
    let mut entries = Vec::new();

    for pkg in sync.packages.values() {
        entries.push(classify(sync, pkg, machine_id));
    }

    entries.sort_by(|a, b| {
        kind_rank(a.kind)
            .cmp(&kind_rank(b.kind))
            .then(status_rank(a.status).cmp(&status_rank(b.status)))
            .then(a.manager.as_str().cmp(b.manager.as_str()))
            .then(a.display_title().cmp(&b.display_title()))
            .then(a.name.cmp(&b.name))
    });
    entries
}

fn kind_rank(kind: PackageKind) -> u8 {
    match kind {
        PackageKind::Application => 0,
        PackageKind::Other => 1,
        PackageKind::Library => 2,
        PackageKind::System => 3,
    }
}

fn status_rank(status: PackageStatus) -> u8 {
    match status {
        PackageStatus::New => 0,
        PackageStatus::UpdateAvailable => 1,
        PackageStatus::Missing => 2,
        PackageStatus::Installed => 3,
        PackageStatus::Ignored => 4,
    }
}

fn classify(sync: &SyncFile, pkg: &Package, machine_id: Uuid) -> DiffEntry {
    let local = pkg.states.get(&machine_id);
    let machine_count = pkg.states.len();
    let ignored = pkg.is_ignored_on(machine_id);
    let acknowledged = pkg.acknowledged_by.contains(&machine_id);

    let (newest_version, newest_machine_name) = newest_elsewhere(sync, pkg, machine_id);

    let status = if ignored {
        PackageStatus::Ignored
    } else if !acknowledged {
        // Remains "new" until viewed/acknowledged on this machine (or ignored).
        PackageStatus::New
    } else if let Some(local_state) = local {
        if let Some(ref remote_ver) = newest_version {
            if version_is_newer(pkg.manager, remote_ver, &local_state.version) {
                PackageStatus::UpdateAvailable
            } else {
                PackageStatus::Installed
            }
        } else {
            PackageStatus::Installed
        }
    } else {
        PackageStatus::Missing
    };

    // Re-run cheap heuristics for older sync rows that defaulted to Other.
    let kind = match pkg.kind {
        PackageKind::Other => kind::classify_kind(pkg.manager, &pkg.name, None),
        other => other,
    };

    // Prefer last update time; fall back to first-known install time.
    let installed_at = local.and_then(|s| s.updated_at.or(s.installed_at));

    DiffEntry {
        key: pkg.key.clone(),
        name: pkg.name.clone(),
        display_name: pkg.display_name.clone(),
        manager: pkg.manager,
        kind,
        status,
        local_version: local.map(|s| s.version.clone()),
        newest_version,
        newest_machine_name,
        homepage: pkg.homepage.clone(),
        machine_count,
        notes: pkg.notes.clone(),
        ignored_globally: pkg.ignored_globally,
        favorite: pkg.favorite,
        installed_at,
    }
}

fn newest_elsewhere(
    sync: &SyncFile,
    pkg: &Package,
    machine_id: Uuid,
) -> (Option<String>, Option<String>) {
    let mut best: Option<(String, Uuid)> = None;

    for (mid, state) in &pkg.states {
        if *mid == machine_id {
            continue;
        }
        match &best {
            None => best = Some((state.version.clone(), *mid)),
            Some((ver, _)) => {
                if version_is_newer(pkg.manager, &state.version, ver) {
                    best = Some((state.version.clone(), *mid));
                }
            }
        }
    }

    match best {
        Some((version, mid)) => {
            let name = sync
                .machines
                .get(&mid)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| mid.to_string());
            (Some(version), Some(name))
        }
        None => (None, None),
    }
}

pub fn version_is_newer(manager: PackageManager, candidate: &str, current: &str) -> bool {
    if candidate == current || candidate == "?" || current == "?" {
        return false;
    }
    match manager {
        PackageManager::Apt => dpkg_compare_lt(current, candidate),
        PackageManager::Snap | PackageManager::Flatpak => {
            // Best-effort: try dpkg rules first (handles many dotted versions), else string.
            if dpkg_available() {
                dpkg_compare_lt(current, candidate)
            } else {
                matches!(compare_dotted(candidate, current), Ordering::Greater)
            }
        }
    }
}

fn dpkg_available() -> bool {
    Command::new("sh")
        .args(["-c", "command -v dpkg >/dev/null 2>&1"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn dpkg_compare_lt(left: &str, right: &str) -> bool {
    Command::new("dpkg")
        .args(["--compare-versions", left, "lt", right])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn compare_dotted(a: &str, b: &str) -> Ordering {
    let parse = |s: &str| -> Vec<u64> {
        s.split(|c: char| !c.is_ascii_digit())
            .filter_map(|p| p.parse().ok())
            .collect()
    };
    let aa = parse(a);
    let bb = parse(b);
    for i in 0..aa.len().max(bb.len()) {
        let x = aa.get(i).copied().unwrap_or(0);
        let y = bb.get(i).copied().unwrap_or(0);
        if x != y {
            return x.cmp(&y);
        }
    }
    a.cmp(b)
}

