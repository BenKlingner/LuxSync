use crate::models::{PackageKind, PackageManager, ScannedPackage};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

pub fn scan_flatpak() -> Result<Vec<ScannedPackage>> {
    if !command_exists("flatpak") {
        return Ok(Vec::new());
    }

    let output = Command::new("flatpak")
        .args(["list", "--app", "--columns=application,name,version,origin"])
        .output()
        .context("failed to run flatpak list")?;
    if !output.status.success() {
        return Ok(Vec::new());
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let mut packages = Vec::new();

    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        if cols.is_empty() || cols[0].is_empty() {
            continue;
        }
        // Fallback if tabs aren't used.
        let cols = if cols.len() == 1 {
            line.split_whitespace().collect::<Vec<_>>()
        } else {
            cols
        };
        if cols.is_empty() {
            continue;
        }

        let app_id = cols[0];
        let pretty = cols.get(1).copied().unwrap_or("").trim();
        let version = cols.get(2).copied().unwrap_or("").to_string();
        let display_name = if pretty.is_empty() || pretty.eq_ignore_ascii_case(app_id) {
            None
        } else {
            Some(pretty.to_string())
        };
        let installed_at = deploy_mtime(app_id);

        packages.push(ScannedPackage {
            name: app_id.to_string(),
            display_name,
            manager: PackageManager::Flatpak,
            kind: PackageKind::Application,
            version: if version.is_empty() {
                "?".to_string()
            } else {
                version
            },
            homepage: Some(format!("https://flathub.org/apps/{app_id}")),
            installed_at,
            updated_at: installed_at,
        });
    }

    Ok(packages)
}

/// app-id → human-readable Flatpak name for installed apps.
pub fn pretty_names() -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    if !command_exists("flatpak") {
        return map;
    }
    let Ok(output) = Command::new("flatpak")
        .args(["list", "--app", "--columns=application,name"])
        .output()
    else {
        return map;
    };
    if !output.status.success() {
        return map;
    }
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        let cols = if cols.len() == 1 {
            line.split_whitespace().collect::<Vec<_>>()
        } else {
            cols
        };
        if cols.len() < 2 {
            continue;
        }
        let app_id = cols[0];
        let pretty = cols[1].trim();
        if pretty.is_empty() || pretty.eq_ignore_ascii_case(app_id) {
            continue;
        }
        map.insert(app_id.to_string(), pretty.to_string());
    }
    map
}

/// Mtime of the active deploy directory (when the current version was installed).
fn deploy_mtime(app_id: &str) -> Option<DateTime<Utc>> {
    for root in flatpak_app_roots() {
        let app_dir = root.join(app_id);
        if !app_dir.is_dir() {
            continue;
        }
        // Prefer the active commit dir: …/arch/branch/<commit>
        if let Some(active) = resolve_active_deploy(&app_dir) {
            if let Some(ts) = path_mtime(&active) {
                return Some(ts);
            }
        }
        // Fall back to app root (rough first-install time).
        if let Some(ts) = path_mtime(&app_dir) {
            return Some(ts);
        }
    }
    None
}

fn flatpak_app_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join(".local/share/flatpak/app"));
    }
    roots.push(PathBuf::from("/var/lib/flatpak/app"));
    roots
}

fn resolve_active_deploy(app_dir: &Path) -> Option<PathBuf> {
    let current = app_dir.join("current");
    let branch_dir = fs::canonicalize(&current).ok()?;
    let active = branch_dir.join("active");
    if active.exists() {
        fs::canonicalize(active).ok()
    } else {
        Some(branch_dir)
    }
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

fn command_exists(name: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {name} >/dev/null 2>&1")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}
