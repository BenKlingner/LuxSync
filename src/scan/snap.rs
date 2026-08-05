use crate::kind;
use crate::models::{PackageManager, ScannedPackage};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::SystemTime;

pub fn scan_snap() -> Result<Vec<ScannedPackage>> {
    if !command_exists("snap") {
        return Ok(Vec::new());
    }

    let output = Command::new("snap")
        .args(["list", "--unicode=never"])
        .output()
        .context("failed to run snap list")?;
    if !output.status.success() {
        // Snap may be installed but the daemon unavailable.
        return Ok(Vec::new());
    }

    let titles = pretty_names();
    let text = String::from_utf8_lossy(&output.stdout);
    let mut packages = Vec::new();

    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 2 {
            continue;
        }
        let name = cols[0];
        // Skip the core/system snap row named "Name" if header somehow repeats.
        if name.eq_ignore_ascii_case("Name") {
            continue;
        }
        let version = cols[1].to_string();
        let display_name = titles.get(name).cloned();
        let installed_at = snap_install_mtime(name);

        packages.push(ScannedPackage {
            name: name.to_string(),
            display_name,
            manager: PackageManager::Snap,
            kind: kind::classify_kind(PackageManager::Snap, name, None),
            version,
            homepage: Some(format!("https://snapcraft.io/{name}")),
            installed_at,
            updated_at: installed_at,
        });
    }

    Ok(packages)
}

/// Prefer the on-disk `.snap` blob mtime (when this revision landed on the machine).
fn snap_install_mtime(name: &str) -> Option<DateTime<Utc>> {
    let current = Path::new("/snap").join(name).join("current");
    let target = fs::canonicalize(current).ok()?;
    let rev = target.file_name()?.to_str()?;
    let snap_blob = Path::new("/var/lib/snapd/snaps").join(format!("{name}_{rev}.snap"));
    if let Some(ts) = path_mtime(&snap_blob) {
        return Some(ts);
    }
    path_mtime(&target)
}

fn path_mtime(path: &Path) -> Option<DateTime<Utc>> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    system_time_to_utc(modified)
}

fn system_time_to_utc(time: SystemTime) -> Option<DateTime<Utc>> {
    let datetime: DateTime<Utc> = time.into();
    Some(datetime)
}

pub fn pretty_names() -> HashMap<String, String> {
    let dir = Path::new("/var/lib/snapd/desktop/applications");
    let Ok(entries) = fs::read_dir(dir) else {
        return HashMap::new();
    };

    let mut map = HashMap::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let snap_name = stem.split('_').next().unwrap_or(stem);
        if map.contains_key(snap_name) {
            continue;
        }
        if let Some(title) = desktop_name(&path) {
            if !title.eq_ignore_ascii_case(snap_name) {
                map.insert(snap_name.to_string(), title);
            }
        }
    }
    map
}

fn desktop_name(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let mut name = None;
    let mut no_display = false;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("Name=") {
            if name.is_none() {
                name = Some(value.trim().to_string());
            }
        } else if line.trim() == "NoDisplay=true" {
            no_display = true;
        }
    }
    if no_display {
        None
    } else {
        name.filter(|n| !n.is_empty())
    }
}

fn command_exists(name: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {name} >/dev/null 2>&1")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}
