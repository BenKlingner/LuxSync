mod apt;
mod flatpak;
mod snap;

use crate::models::{PackageManager, ScannedPackage, SyncFile};
use anyhow::Result;

pub fn scan_all() -> Result<Vec<ScannedPackage>> {
    let mut packages = Vec::new();

    match apt::scan_apt() {
        Ok(mut items) => packages.append(&mut items),
        Err(err) => eprintln!("APT scan warning: {err:#}"),
    }
    match snap::scan_snap() {
        Ok(mut items) => packages.append(&mut items),
        Err(err) => eprintln!("Snap scan warning: {err:#}"),
    }
    match flatpak::scan_flatpak() {
        Ok(mut items) => packages.append(&mut items),
        Err(err) => eprintln!("Flatpak scan warning: {err:#}"),
    }

    packages.sort_by(|a, b| {
        a.manager
            .as_str()
            .cmp(b.manager.as_str())
            .then(a.name.cmp(&b.name))
    });
    Ok(packages)
}

/// Fill missing human-readable titles from local Flatpak / desktop metadata.
/// Returns how many packages were updated.
pub fn fill_missing_display_names(sync: &mut SyncFile) -> usize {
    let needs_any = sync.packages.values().any(|p| p.display_name.is_none());
    if !needs_any {
        return 0;
    }

    let flatpak = flatpak::pretty_names();
    let snap = snap::pretty_names();
    let apt_names: Vec<String> = sync
        .packages
        .values()
        .filter(|p| p.manager == PackageManager::Apt && p.display_name.is_none())
        .map(|p| p.name.clone())
        .collect();
    let apt = apt::pretty_names_for(&apt_names);

    let mut filled = 0;
    for pkg in sync.packages.values_mut() {
        if pkg.display_name.is_some() {
            continue;
        }
        let candidate = match pkg.manager {
            PackageManager::Flatpak => flatpak.get(&pkg.name).cloned(),
            PackageManager::Snap => snap.get(&pkg.name).cloned(),
            PackageManager::Apt => apt.get(&pkg.name).cloned(),
        };
        if let Some(title) = usable_display_name(&pkg.name, candidate) {
            pkg.display_name = Some(title);
            filled += 1;
        }
    }
    filled
}

fn usable_display_name(package_name: &str, display_name: Option<String>) -> Option<String> {
    let trimmed = display_name?.trim().to_string();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(package_name) {
        None
    } else {
        Some(trimmed)
    }
}
