use crate::config::{self, AppConfig};
use crate::diff::build_diff;
use crate::gui;
use crate::models::PackageStatus;
use crate::scan;
use crate::sync_file::{merge_scan, FileSyncStore, SyncStore};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(
    name = "luxsync",
    version,
    about = "Sync installed Linux software across machines"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Launch the graphical interface (default)
    Gui,
    /// Scan this machine and merge into the sync file
    Scan {
        /// Path to the shared sync JSON (overrides saved config)
        #[arg(long, short)]
        file: Option<PathBuf>,
    },
    /// Show a text diff against the sync file without writing
    Diff {
        #[arg(long, short)]
        file: Option<PathBuf>,
    },
}

/// Parse CLI args and run the selected command.
///
/// LuxSync Cloud builds should call [`crate::sync_store::register_cloud_backend`]
/// before this.
pub fn run() -> ExitCode {
    let cli = Cli::parse();
    match cli.command.unwrap_or(Commands::Gui) {
        Commands::Gui => match gui::run_gui() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("GUI error: {err}");
                ExitCode::FAILURE
            }
        },
        Commands::Scan { file } => match run_scan(file) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("Error: {err:#}");
                ExitCode::FAILURE
            }
        },
        Commands::Diff { file } => match run_diff(file) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("Error: {err:#}");
                ExitCode::FAILURE
            }
        },
    }
}

fn load_cfg_and_path(file: Option<PathBuf>) -> anyhow::Result<(AppConfig, PathBuf)> {
    let mut cfg = config::load_config()?;
    if let Some(path) = file {
        cfg.sync_path = Some(path);
        config::save_config(&cfg)?;
    }
    let path = cfg
        .sync_path
        .clone()
        .ok_or_else(|| anyhow::anyhow!("No sync file set. Pass --file PATH or choose one in the GUI."))?;
    Ok((cfg, path))
}

fn run_scan(file: Option<PathBuf>) -> anyhow::Result<()> {
    let (cfg, path) = load_cfg_and_path(file)?;
    let store = FileSyncStore::new(path);
    let mut sync = store.load()?;
    let scanned = scan::scan_all()?;
    println!("Scanned {} packages", scanned.len());
    merge_scan(&mut sync, cfg.machine_id, &cfg.machine_name, &scanned);
    store.save(&sync)?;
    println!("Wrote {}", store.path().display());
    Ok(())
}

fn run_diff(file: Option<PathBuf>) -> anyhow::Result<()> {
    let (cfg, path) = load_cfg_and_path(file)?;
    let store = FileSyncStore::new(path);
    let sync = store.load()?;
    let now = chrono::Utc::now();
    let new_since = cfg
        .last_ui_open_at
        .unwrap_or_else(|| now - chrono::Duration::days(3));
    let entries = build_diff(&sync, cfg.machine_id, new_since);
    if entries.is_empty() {
        println!(
            "No packages in sync file yet. Run: luxsync scan --file {}",
            store.path().display()
        );
        return Ok(());
    }
    for entry in entries {
        let local = entry.local_version.as_deref().unwrap_or("-");
        let status = match entry.status {
            PackageStatus::New => "new",
            PackageStatus::Missing => "missing",
            PackageStatus::UpdateAvailable => "update",
            PackageStatus::Installed => "installed",
            PackageStatus::Ignored => "ignored",
        };
        println!(
            "{status:11} {:8} {:40} local={local}",
            entry.manager, entry.name
        );
    }
    Ok(())
}
