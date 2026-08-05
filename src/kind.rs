use crate::models::{PackageKind, PackageManager};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;

/// Classify a package for UI filtering/grouping.
pub fn classify_kind(manager: PackageManager, name: &str, apt_meta: Option<&AptKindMeta>) -> PackageKind {
    match manager {
        PackageManager::Flatpak => PackageKind::Application,
        PackageManager::Snap => classify_snap(name),
        PackageManager::Apt => classify_apt(name, apt_meta),
    }
}

fn classify_snap(name: &str) -> PackageKind {
    // Platform / content snaps — not end-user apps.
    let system_snaps = [
        "bare",
        "core",
        "core18",
        "core20",
        "core22",
        "core24",
        "snapd",
        "gtk-common-themes",
        "gnome-3-28-1804",
        "gnome-3-38-2004",
        "gnome-42-2204",
        "gnome-46-2404",
        "mesa-2404",
        "mesa-core22",
        "cups",
    ];
    if system_snaps.iter().any(|s| *s == name)
        || name.starts_with("core2")
        || name.starts_with("gtk-common-themes")
        || name.starts_with("mesa-")
        || (name.starts_with("gnome-") && name.chars().any(|c| c.is_ascii_digit()))
        || name.ends_with("-runtime")
    {
        return PackageKind::System;
    }
    PackageKind::Application
}

fn classify_apt(name: &str, apt_meta: Option<&AptKindMeta>) -> PackageKind {
    let essential = apt_meta.is_some_and(|m| m.essential.contains(name));
    let system_priority = apt_meta.is_some_and(|m| m.system_priority.contains(name));
    let has_desktop = apt_meta.is_some_and(|m| m.has_desktop.contains(name));

    if essential {
        return PackageKind::System;
    }
    // Libraries before priority/system heuristics — many libs are Priority: important.
    if looks_like_library(name) {
        return PackageKind::Library;
    }
    if system_priority || is_known_system_package(name) {
        return PackageKind::System;
    }
    if has_desktop || desktop_file_exists(name) || looks_like_app_name(name) {
        return PackageKind::Application;
    }
    PackageKind::Other
}

fn looks_like_library(name: &str) -> bool {
    name.starts_with("lib")
        || name.ends_with("-dev")
        || name.ends_with("-dbg")
        || name.ends_with("-common")
        || name.ends_with("-data")
        || name.ends_with("-doc")
        || name.contains("-runtime")
        || name.starts_with("python3-")
        || name.starts_with("gir1.2-")
        || name.starts_with("fonts-")
}

fn looks_like_app_name(name: &str) -> bool {
    // Specific product names only — avoid broad words like "desktop" / "manager".
    let exact_or_prefix = [
        "brave-browser",
        "google-chrome",
        "chromium-browser",
        "firefox",
        "code",
        "cursor",
        "slack",
        "discord",
        "steam",
        "vlc",
        "gimp",
        "inkscape",
        "blender",
        "obs-studio",
        "zoom",
        "teams",
        "spotify",
        "signal-desktop",
        "telegram",
        "mailspring",
        "warp-terminal",
        "claude-desktop",
        "pureref",
        "opencode",
        "mpv",
        "nemo",
        "winehq-",
        "xnview",
    ];
    exact_or_prefix
        .iter()
        .any(|needle| name == *needle || name.starts_with(needle))
}

fn is_known_system_package(name: &str) -> bool {
    let prefixes = [
        "base-",
        "linux-",
        "ubuntu-",
        "zorin-",
        "systemd",
        "initramfs",
        "grub",
        "plymouth",
        "network-manager",
        "networkd",
        "dbus",
        "udev",
        "util-linux",
        "coreutils",
        "bsdutils",
        "ncurses",
        "perl-base",
        "bash",
        "dash",
        "login",
        "passwd",
        "adduser",
        "apt",
        "dpkg",
        "debconf",
        "ca-certificates",
        "tzdata",
        "locales",
        "console-",
        "kbd",
        "keyboard-",
        "xserver-",
        "xorg",
        "wayland",
        "pipewire",
        "pulseaudio",
        "alsa-",
        "cups",
        "avahi",
        "cron",
        "rsyslog",
        "sudo",
        "polkit",
        "policykit",
        "packagekit",
        "snapd",
        "flatpak",
        "fwupd",
        "thermald",
        "irqbalance",
        "ufw",
        "apparmor",
        "lightdm",
        "gdm3",
        "sddm",
    ];
    if prefixes.iter().any(|p| name == *p || name.starts_with(p)) {
        return true;
    }
    matches!(
        name,
        "apt-utils"
            | "apt-file"
            | "mount"
            | "fdisk"
            | "e2fsprogs"
            | "netplan.io"
            | "iproute2"
            | "iputils-ping"
            | "procps"
            | "psmisc"
            | "findutils"
            | "grep"
            | "gzip"
            | "hostname"
            | "less"
            | "mawk"
            | "nano"
            | "vim-tiny"
            | "whiptail"
            | "xxd"
            | "zlib1g"
            | "libc6"
            | "libgcc-s1"
            | "gcc-14-base"
            | "sensible-utils"
            | "shared-mime-info"
            | "xdg-user-dirs"
            | "xauth"
    )
}

fn desktop_file_exists(name: &str) -> bool {
    if Path::new(&format!("/usr/share/applications/{name}.desktop")).exists() {
        return true;
    }
    let Ok(entries) = fs::read_dir("/usr/share/applications") else {
        return false;
    };
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let fname = fname.to_string_lossy();
        if fname.starts_with(name) && fname.ends_with(".desktop") {
            return true;
        }
    }
    false
}

#[derive(Debug, Default)]
pub struct AptKindMeta {
    pub essential: HashSet<String>,
    pub system_priority: HashSet<String>,
    pub has_desktop: HashSet<String>,
}

impl AptKindMeta {
    pub fn load_for<'a, I>(packages: I) -> Self
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut meta = Self::default();
        meta.load_priorities();
        for pkg in packages {
            if package_ships_desktop(pkg) {
                meta.has_desktop.insert(pkg.to_string());
            }
        }
        meta
    }

    fn load_priorities(&mut self) {
        let Ok(output) = Command::new("dpkg-query")
            .args(["-W", "-f=${Package}\t${Essential}\t${Priority}\n"])
            .output()
        else {
            return;
        };
        if !output.status.success() {
            return;
        }
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let mut parts = line.split('\t');
            let Some(pkg) = parts.next() else { continue };
            let essential = parts.next().unwrap_or("");
            let priority = parts.next().unwrap_or("");
            if essential.eq_ignore_ascii_case("yes") {
                self.essential.insert(pkg.to_string());
            }
            if matches!(priority, "required" | "important") {
                self.system_priority.insert(pkg.to_string());
            }
        }
    }
}

fn package_ships_desktop(pkg: &str) -> bool {
    let list_path = format!("/var/lib/dpkg/info/{pkg}.list");
    let Ok(content) = fs::read_to_string(list_path) else {
        return false;
    };
    content.lines().any(|l| l.ends_with(".desktop"))
}

/// Convenience for scanners: classify many APT packages with shared metadata.
pub fn classify_apt_packages<'a, I>(names: I) -> HashMap<String, PackageKind>
where
    I: IntoIterator<Item = &'a str>,
{
    let names: Vec<&str> = names.into_iter().collect();
    let meta = AptKindMeta::load_for(names.iter().copied());
    names
        .into_iter()
        .map(|name| {
            (
                name.to_string(),
                classify_kind(PackageManager::Apt, name, Some(&meta)),
            )
        })
        .collect()
}
