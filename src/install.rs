use crate::models::{DiffEntry, PackageManager};
use anyhow::{bail, Context, Result};
use std::process::Command;

pub fn install_command(manager: PackageManager, name: &str) -> String {
    match manager {
        PackageManager::Apt => format!("sudo apt install {name}"),
        PackageManager::Snap => format!("sudo snap install {name}"),
        PackageManager::Flatpak => format!("flatpak install -y {name}"),
    }
}

pub fn package_store_url(entry: &DiffEntry) -> Option<String> {
    if let Some(homepage) = &entry.homepage {
        if url_is_usable(homepage) {
            return Some(homepage.clone());
        }
    }
    match entry.manager {
        PackageManager::Apt => Some(format!(
            "https://packages.ubuntu.com/search?keywords={}",
            entry.name
        )),
        PackageManager::Snap => Some(format!("https://snapcraft.io/{}", entry.name)),
        PackageManager::Flatpak => Some(format!("https://flathub.org/apps/{}", entry.name)),
    }
}

/// True when a URL looks openable (not redacted/obfuscated/malformed).
///
/// Catches vendor placeholders like `https://********.**********.com/...`.
pub fn url_is_usable(url: &str) -> bool {
    let url = url.trim();
    if url.is_empty() || url.contains(|c: char| c.is_whitespace() || c == '*') {
        return false;
    }

    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };

    // Drop path/query/fragment, then optional userinfo.
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let hostport = authority.rsplit('@').next().unwrap_or("");
    if hostport.is_empty() {
        return false;
    }

    // IPv6 literals are rare for package pages; reject brackets for simplicity.
    if hostport.starts_with('[') {
        return false;
    }

    let host = match hostport.rsplit_once(':') {
        Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => hostport,
    };

    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || !host.contains('.') {
        return false;
    }

    host.split('.').all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// Open a terminal running the install command (best-effort across common emulators).
pub fn open_install_terminal(manager: PackageManager, name: &str) -> Result<()> {
    let cmd = install_command(manager, name);
    let shell_cmd = format!(
        "bash -lc {}; echo; echo 'Press Enter to close…'; read",
        shell_escape(&cmd)
    );

    let candidates: &[(&str, &[&str])] = &[
        ("x-terminal-emulator", &["-e"]),
        ("gnome-terminal", &["--"]),
        ("kgx", &["-e"]),
        ("xfce4-terminal", &["-e"]),
        ("konsole", &["-e"]),
        ("mate-terminal", &["-e"]),
        ("xterm", &["-e"]),
    ];

    for (bin, args) in candidates {
        if !command_exists(bin) {
            continue;
        }
        let mut command = Command::new(bin);
        command.args(*args);
        if *bin == "gnome-terminal" {
            command.arg("bash").arg("-lc").arg(&shell_cmd);
        } else {
            command.arg("bash").arg("-lc").arg(&shell_cmd);
        }
        match command.spawn() {
            Ok(_) => return Ok(()),
            Err(err) => eprintln!("failed to launch {bin}: {err}"),
        }
    }

    bail!("no supported terminal emulator found to run installs")
}

pub fn open_url(url: &str) -> Result<()> {
    open::that(url).with_context(|| format!("failed to open URL {url}"))
}

fn command_exists(name: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {name} >/dev/null 2>&1")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn shell_escape(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::url_is_usable;

    #[test]
    fn rejects_asterisk_redacted_hosts() {
        assert!(!url_is_usable(
            "https://********.**********.com/remotepc/linux/kode/app/suite/blob/master/README.md"
        ));
    }

    #[test]
    fn accepts_normal_https_urls() {
        assert!(url_is_usable("https://github.com/yaml/pyyaml"));
        assert!(url_is_usable("http://e2fsprogs.sourceforge.net"));
        assert!(url_is_usable(
            "https://packages.ubuntu.com/search?keywords=mailspring"
        ));
    }

    #[test]
    fn rejects_empty_and_non_http() {
        assert!(!url_is_usable(""));
        assert!(!url_is_usable("ftp://example.com/a"));
        assert!(!url_is_usable("not a url"));
    }
}
