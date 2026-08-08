use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SyncFrequency {
    Hourly,
    #[default]
    Daily,
}

impl SyncFrequency {
    pub fn label(self) -> &'static str {
        match self {
            Self::Hourly => "Once per hour",
            Self::Daily => "Daily",
        }
    }

    pub fn interval(self) -> Duration {
        match self {
            Self::Hourly => Duration::from_secs(60 * 60),
            Self::Daily => Duration::from_secs(24 * 60 * 60),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub machine_id: Uuid,
    pub machine_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_path: Option<PathBuf>,
    /// Launch LuxSync when the user logs in (XDG autostart).
    #[serde(default)]
    pub launch_at_startup: bool,
    /// How often to auto-refresh after the initial post-startup sync.
    #[serde(default)]
    pub sync_frequency: SyncFrequency,
    /// Last time the LuxSync GUI was opened on this machine (local only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ui_open_at: Option<DateTime<Utc>>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            machine_id: Uuid::new_v4(),
            machine_name: default_machine_name(),
            sync_path: None,
            launch_at_startup: false,
            sync_frequency: SyncFrequency::Daily,
            last_ui_open_at: None,
        }
    }
}

fn default_machine_name() -> String {
    hostname::get_hostname().unwrap_or_else(|| "This computer".to_string())
}

pub fn config_path() -> Result<PathBuf> {
    let dir = dirs::config_dir()
        .context("could not resolve config directory")?
        .join("luxsync");
    Ok(dir.join("config.json"))
}

pub fn load_config() -> Result<AppConfig> {
    let path = config_path()?;
    if !path.exists() {
        let cfg = AppConfig::default();
        save_config(&cfg)?;
        return Ok(cfg);
    }
    let text = fs::read_to_string(&path)
        .with_context(|| format!("failed to read config {}", path.display()))?;
    let cfg: AppConfig = serde_json::from_str(&text)
        .with_context(|| format!("failed to parse config {}", path.display()))?;
    Ok(cfg)
}

pub fn save_config(cfg: &AppConfig) -> Result<()> {
    let path = config_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(cfg)?;
    // Atomic-ish replace so a crash mid-write doesn't wipe settings.
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text + "\n")
        .with_context(|| format!("failed to write {}", tmp.display()))?;
    fs::rename(&tmp, &path).with_context(|| {
        format!(
            "failed to replace config {} (is it writable by your user?)",
            path.display()
        )
    })?;
    Ok(())
}

/// Human-readable location of the settings file (for UI).
pub fn config_path_display() -> String {
    config_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "~/.config/luxsync/config.json".into())
}

pub fn resolve_sync_path(cfg: &AppConfig) -> Option<PathBuf> {
    cfg.sync_path.clone()
}

pub fn set_sync_path(cfg: &mut AppConfig, path: impl AsRef<Path>) -> Result<()> {
    cfg.sync_path = Some(path.as_ref().to_path_buf());
    save_config(cfg)
}

fn autostart_desktop_path() -> Result<PathBuf> {
    let dir = dirs::config_dir()
        .context("could not resolve config directory")?
        .join("autostart");
    Ok(dir.join("luxsync.desktop"))
}

pub fn is_autostart_installed() -> bool {
    autostart_desktop_path()
        .map(|p| p.is_file())
        .unwrap_or(false)
}

/// Install or remove `~/.config/autostart/luxsync.desktop`.
pub fn set_autostart(enabled: bool) -> Result<()> {
    let path = autostart_desktop_path()?;
    if enabled {
        let exe = std::env::current_exe()
            .context("could not resolve current executable path")?;
        let exec = shlex_quote_path(&exe);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        let contents = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=LuxSync\n\
             Comment=Sync installed Linux software across machines\n\
             Exec={exec}\n\
             Terminal=false\n\
             X-GNOME-Autostart-enabled=true\n"
        );
        fs::write(&path, contents)
            .with_context(|| format!("failed to write {}", path.display()))?;
    } else if path.exists() {
        fs::remove_file(&path)
            .with_context(|| format!("failed to remove {}", path.display()))?;
    }
    Ok(())
}

/// Make the XDG autostart entry match `desired`, refreshing the Exec path when enabled.
pub fn ensure_autostart(desired: bool) -> Result<()> {
    if desired {
        set_autostart(true)
    } else if is_autostart_installed() {
        set_autostart(false)
    } else {
        Ok(())
    }
}

fn shlex_quote_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-+:@,%=".contains(c))
    {
        s.into_owned()
    } else {
        format!("\"{}\"", s.replace('"', "\\\""))
    }
}

/// Tiny hostname helper without an extra crate.
mod hostname {
    use std::process::Command;

    pub fn get_hostname() -> Option<String> {
        if let Ok(h) = std::fs::read_to_string("/etc/hostname") {
            let h = h.trim();
            if !h.is_empty() {
                return Some(h.to_string());
            }
        }
        Command::new("hostname")
            .output()
            .ok()
            .and_then(|o| {
                let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if s.is_empty() { None } else { Some(s) }
            })
    }
}

pub use hostname::get_hostname;
