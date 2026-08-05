use crate::kind;
use crate::models::{PackageManager, ScannedPackage};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::SystemTime;

/// User-installed APT packages: `apt-mark showmanual`.
///
/// These are packages marked "manual" (intentionally installed), not every
/// auto-installed dependency pulled in by something else.
pub fn scan_apt() -> Result<Vec<ScannedPackage>> {
    if !command_exists("apt-mark") {
        return Ok(Vec::new());
    }

    let output = Command::new("apt-mark")
        .arg("showmanual")
        .output()
        .context("failed to run apt-mark showmanual")?;
    if !output.status.success() {
        anyhow::bail!(
            "apt-mark showmanual failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let versions = package_versions()?;
    let names: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let kinds = kind::classify_apt_packages(names.iter().map(String::as_str));
    let desktop_titles = pretty_names_for(&names);
    let mut packages = Vec::new();

    for name in names {
        let version = versions
            .get(&name)
            .cloned()
            .unwrap_or_else(|| "?".to_string());
        let installed_at = list_file_mtime(&name);
        let kind = kinds
            .get(&name)
            .copied()
            .unwrap_or(crate::models::PackageKind::Other);
        let display_name = desktop_titles.get(&name).cloned();

        packages.push(ScannedPackage {
            name: name.clone(),
            display_name,
            manager: PackageManager::Apt,
            kind,
            version,
            homepage: Some(format!(
                "https://packages.ubuntu.com/search?keywords={name}"
            )),
            installed_at,
            updated_at: installed_at,
        });
    }

    Ok(packages)
}

fn package_versions() -> Result<HashMap<String, String>> {
    let output = Command::new("dpkg-query")
        .args(["-W", "-f=${Package}\t${Version}\n"])
        .output()
        .context("failed to run dpkg-query")?;
    if !output.status.success() {
        anyhow::bail!(
            "dpkg-query failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let mut map = HashMap::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut parts = line.splitn(2, '\t');
        let Some(name) = parts.next() else { continue };
        let Some(version) = parts.next() else { continue };
        // Keep the first version if multi-arch repeats a package name.
        map.entry(name.to_string())
            .or_insert_with(|| version.to_string());
    }
    Ok(map)
}

pub fn pretty_names_for(names: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for name in names {
        if let Some(title) = desktop_title_for_package(name) {
            map.insert(name.clone(), title);
        }
    }
    map
}

fn desktop_title_for_package(name: &str) -> Option<String> {
    let candidates = [
        format!("/var/lib/dpkg/info/{name}.list"),
        format!("/var/lib/dpkg/info/{name}:amd64.list"),
        format!("/var/lib/dpkg/info/{name}:i386.list"),
    ];
    for list_path in candidates {
        let Ok(text) = fs::read_to_string(&list_path) else {
            continue;
        };
        for line in text.lines() {
            let path = line.trim();
            if !path.ends_with(".desktop") || !path.contains("/applications/") {
                continue;
            }
            if let Some(title) = desktop_name(Path::new(path)) {
                if !title.eq_ignore_ascii_case(name) {
                    return Some(title);
                }
            }
        }
    }
    None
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

fn list_file_mtime(name: &str) -> Option<DateTime<Utc>> {
    let candidates = [
        format!("/var/lib/dpkg/info/{name}.list"),
        format!("/var/lib/dpkg/info/{name}:amd64.list"),
        format!("/var/lib/dpkg/info/{name}:i386.list"),
    ];
    for path in candidates {
        let Ok(meta) = fs::metadata(path) else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        return system_time_to_utc(modified);
    }
    None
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
