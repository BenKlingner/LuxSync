use crate::config::{self, AppConfig, SyncFrequency};
use crate::diff::build_diff;
use crate::install;
use crate::models::{DiffEntry, PackageKind, PackageManager, PackageStatus, SyncFile};
use crate::scan;
use crate::sync_file::{
    acknowledge_package, ignore_package_globally, ignore_package_here, mark_install_action,
    merge_scan, merge_sync_documents, set_package_favorite, set_package_notes, unignore_package,
    FileSyncStore, SyncStore,
};
use crate::sync_store::{self, is_sync_conflict};
use chrono::{DateTime, Utc};
use eframe::egui::{self, Align2, Color32, RichText, Vec2};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilterTab {
    New,
    Missing,
    Updates,
    Installed,
    Favorites,
    Ignored,
    All,
}

impl FilterTab {
    fn label(self) -> &'static str {
        match self {
            Self::New => "New",
            Self::Missing => "Missing",
            Self::Updates => "Updates",
            Self::Installed => "Installed",
            Self::Favorites => "Favorites",
            Self::Ignored => "Ignored",
            Self::All => "All",
        }
    }

    fn matches(self, status: PackageStatus) -> bool {
        match self {
            Self::All => status != PackageStatus::Ignored,
            Self::New => status == PackageStatus::New,
            Self::Missing => status == PackageStatus::Missing,
            Self::Updates => status == PackageStatus::UpdateAvailable,
            Self::Installed => status == PackageStatus::Installed,
            Self::Favorites => false, // handled via favorite flag
            Self::Ignored => status == PackageStatus::Ignored,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KindFilter {
    Applications,
    System,
    Libraries,
    Other,
    All,
}

impl KindFilter {
    fn label(self) -> &'static str {
        match self {
            Self::Applications => "Apps",
            Self::System => "System",
            Self::Libraries => "Libraries",
            Self::Other => "Other",
            Self::All => "All kinds",
        }
    }

    fn matches(self, kind: PackageKind) -> bool {
        match self {
            Self::All => true,
            Self::Applications => kind == PackageKind::Application,
            Self::System => kind == PackageKind::System,
            Self::Libraries => kind == PackageKind::Library,
            Self::Other => kind == PackageKind::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SortMode {
    #[default]
    Name,
    Installed,
}

impl SortMode {
    fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Installed => "Installed",
        }
    }
}

#[derive(Clone)]
enum Dialog {
    Ignore { key: String, name: String },
    Notes { key: String, name: String },
    OpenUrl { name: String, url: String },
    InstallCommand { name: String, cmd: String },
    Settings,
}

/// Delay before the first automatic sync after the app starts (covers login/boot settle).
const STARTUP_SYNC_DELAY: Duration = Duration::from_secs(5 * 60);
/// Idle wait after a local edit before pushing to the sync store.
const PUSH_DEBOUNCE: Duration = Duration::from_secs(5 * 60);
/// How often to re-apply the XDG autostart entry while the app is running.
const AUTOSTART_RECHECK: Duration = Duration::from_secs(60 * 60);
/// Max pull→merge→save attempts when the store reports an etag conflict.
const MAX_CONFLICT_RETRIES: u32 = 3;

pub struct LuxSyncApp {
    config: AppConfig,
    sync: SyncFile,
    /// Last successfully synced document (merge base for conflict recovery).
    base_sync: SyncFile,
    entries: Vec<DiffEntry>,
    sync_path_text: String,
    machine_name_text: String,
    status_message: String,
    filter: FilterTab,
    kind_filter: KindFilter,
    /// Empty = all computers. Otherwise show packages tracked on ANY selected machine.
    machine_filter: HashSet<Uuid>,
    /// Empty = all package managers.
    manager_filter: HashSet<PackageManager>,
    notes_only: bool,
    sort_mode: SortMode,
    search: String,
    dirty: bool,
    /// When set, a debounced push is due at this instant.
    pending_push_at: Option<Instant>,
    dialog: Option<Dialog>,
    notes_draft: String,
    expanded_notes: HashSet<String>,
    markdown_cache: CommonMarkCache,
    /// Installs started via LuxSync that are not local yet; applied after scan.
    pending_install_at: HashMap<String, DateTime<Utc>>,
    started_at: Instant,
    initial_auto_sync_done: bool,
    last_auto_sync: Option<Instant>,
    last_autostart_check: Instant,
    refresh_icon: egui::TextureHandle,
    /// Background cloud sign-in (must not block the UI thread — that freezes/crashes egui).
    cloud_sign_in_rx: Option<mpsc::Receiver<Result<String, String>>>,
    /// Packages with event time after this count as New for this UI session.
    session_new_since: DateTime<Utc>,
}

impl LuxSyncApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_visual_quality(&cc.egui_ctx);
        let refresh_icon = {
            let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/refresh.png"))
                .expect("refresh.png");
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            );
            // Linear filtering; mipmaps help when the backend supports them (glow).
            cc.egui_ctx.load_texture(
                "refresh",
                image,
                egui::TextureOptions::LINEAR
                    .with_mipmap_mode(Some(egui::TextureFilter::Linear)),
            )
        };
        let (mut config, load_msg) = match config::load_config() {
            Ok(cfg) => (cfg, None),
            Err(err) => (
                AppConfig::default(),
                Some(format!(
                    "Could not load settings ({err:#}). Using temporary defaults — fix permissions on {}",
                    config::config_path_display()
                )),
            ),
        };
        let ui_now = Utc::now();
        let session_new_since = config
            .last_ui_open_at
            .unwrap_or_else(|| ui_now - chrono::Duration::days(3));
        config.last_ui_open_at = Some(ui_now);
        if let Err(err) = config::save_config(&config) {
            eprintln!("Could not save last UI open time: {err:#}");
        }
        let sync_path_text = config
            .sync_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let machine_name_text = config.machine_name.clone();

        let now = Instant::now();
        let had_load_error = load_msg.is_some();
        let mut app = Self {
            config,
            sync: SyncFile::default(),
            base_sync: SyncFile::default(),
            entries: Vec::new(),
            sync_path_text,
            machine_name_text,
            status_message: load_msg.unwrap_or_else(|| {
                format!(
                    "Settings: {} — open Settings to choose a sync file, then Refresh.",
                    config::config_path_display()
                )
            }),
            filter: FilterTab::Missing,
            kind_filter: KindFilter::Applications,
            machine_filter: HashSet::new(),
            manager_filter: HashSet::new(),
            notes_only: false,
            sort_mode: SortMode::Name,
            search: String::new(),
            dirty: false,
            pending_push_at: None,
            dialog: None,
            notes_draft: String::new(),
            expanded_notes: HashSet::new(),
            markdown_cache: CommonMarkCache::default(),
            pending_install_at: HashMap::new(),
            started_at: now,
            initial_auto_sync_done: false,
            last_auto_sync: None,
            last_autostart_check: now,
            refresh_icon,
            cloud_sign_in_rx: None,
            session_new_since,
        };
        if let Err(err) = config::ensure_autostart(app.config.launch_at_startup) {
            if !had_load_error {
                app.status_message = format!("Autostart setup: {err:#}");
            }
        }
        if app.has_sync_target() {
            app.reload_sync_file();
        }
        app
    }

    fn sync_path(&self) -> Option<PathBuf> {
        let trimmed = self.sync_path_text.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed))
        }
    }

    fn file_store(&self) -> Option<FileSyncStore> {
        self.sync_path().map(FileSyncStore::new)
    }

    /// Prefer encrypted LuxSync Cloud when entitled; otherwise the local sync file.
    fn open_active_store(&self) -> Result<Box<dyn SyncStore>, String> {
        if let Some(backend) = sync_store::cloud_backend() {
            if backend.account_status().entitled {
                return backend.open_store().map_err(|err| format!("{err:#}"));
            }
        }
        match self.file_store() {
            Some(store) => Ok(Box::new(store)),
            None => Err(
                "Set a sync file path in Settings, or sign in to LuxSync Cloud.".into(),
            ),
        }
    }

    fn sync_target_label(&self) -> String {
        if let Some(backend) = sync_store::cloud_backend() {
            if backend.account_status().entitled {
                return "LuxSync Cloud".into();
            }
        }
        self.sync_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(no sync target)".into())
    }

    fn has_sync_target(&self) -> bool {
        if let Some(backend) = sync_store::cloud_backend() {
            if backend.account_status().entitled {
                return true;
            }
        }
        self.sync_path().is_some()
    }

    fn reload_sync_file(&mut self) {
        let store = match self.open_active_store() {
            Ok(store) => store,
            Err(err) => {
                self.status_message = err;
                return;
            }
        };
        let label = self.sync_target_label();
        match store.load() {
            Ok(sync) => {
                self.sync = sync.clone();
                self.base_sync = sync;
                let filled = scan::fill_missing_display_names(&mut self.sync);
                self.recompute_diff();
                if filled > 0 {
                    self.mark_pending_push();
                    self.status_message =
                        format!("Loaded {label} — added {filled} readable names (sync pending)");
                } else {
                    self.dirty = false;
                    self.pending_push_at = None;
                    self.status_message = format!("Loaded {label}");
                }
            }
            Err(err) => self.status_message = format!("Load failed: {err:#}"),
        }
    }

    fn recompute_diff(&mut self) {
        self.entries = build_diff(&self.sync, self.config.machine_id, self.session_new_since);
    }

    fn persist_config(&mut self) -> bool {
        self.config.machine_name = self.machine_name_text.trim().to_string();
        if self.config.machine_name.is_empty() {
            self.config.machine_name = "This computer".into();
            self.machine_name_text = self.config.machine_name.clone();
        }
        self.config.sync_path = self.sync_path();
        match config::save_config(&self.config) {
            Ok(()) => true,
            Err(err) => {
                self.status_message = format!(
                    "Could not remember settings ({err:#}). Check write access to {}",
                    config::config_path_display()
                );
                false
            }
        }
    }

    /// Mark in-memory edits dirty and schedule a debounced push.
    fn mark_pending_push(&mut self) {
        self.dirty = true;
        self.pending_push_at = Some(Instant::now() + PUSH_DEBOUNCE);
        let mins = PUSH_DEBOUNCE.as_secs() / 60;
        if !self.status_message.starts_with("Changes pending") {
            self.status_message = format!("Changes pending — syncing in ~{mins}m");
        }
    }

    /// Pull remote, three-way merge with local edits, optionally rescan, then save.
    ///
    /// Retries on etag conflicts. Returns `true` on success.
    fn flush_pending_sync(&mut self, scan: bool) -> bool {
        if !self.has_sync_target() {
            self.mark_flush_failed(
                "Changes pending — set a sync file path or sign in to LuxSync Cloud.".into(),
            );
            return false;
        }

        let mut attempts = 0u32;
        loop {
            let store = match self.open_active_store() {
                Ok(store) => store,
                Err(err) => {
                    self.mark_flush_failed(format!("Changes pending — {err}"));
                    return false;
                }
            };

            let remote = match store.load() {
                Ok(sync) => sync,
                Err(err) => {
                    self.mark_flush_failed(format!("Sync load failed: {err:#}"));
                    return false;
                }
            };

            let mut merged = merge_sync_documents(&self.base_sync, &self.sync, &remote);

            if scan {
                match scan::scan_all() {
                    Ok(scanned) => {
                        merge_scan(
                            &mut merged,
                            self.config.machine_id,
                            &self.config.machine_name,
                            &scanned,
                        );
                    }
                    Err(err) => {
                        self.mark_flush_failed(format!("Scan failed: {err:#}"));
                        return false;
                    }
                }
                self.sync = merged;
                self.apply_pending_install_times();
                merged = self.sync.clone();
                let _ = scan::fill_missing_display_names(&mut merged);
            }

            match store.save(&merged) {
                Ok(()) => {
                    self.sync = merged.clone();
                    self.base_sync = merged;
                    self.dirty = false;
                    self.pending_push_at = None;
                    self.recompute_diff();
                    if scan {
                        self.last_auto_sync = Some(Instant::now());
                    } else {
                        self.status_message =
                            format!("Synced · {}", self.sync_target_label());
                    }
                    return true;
                }
                Err(err) if is_sync_conflict(&err) && attempts < MAX_CONFLICT_RETRIES => {
                    attempts += 1;
                    // Keep merged local working copy; retry with fresh remote.
                    self.sync = merged;
                    continue;
                }
                Err(err) => {
                    self.mark_flush_failed(format!("Sync save failed: {err:#}"));
                    return false;
                }
            }
        }
    }

    fn mark_flush_failed(&mut self, message: String) {
        self.dirty = true;
        // Avoid retrying every frame when the due time is already past.
        self.pending_push_at = Some(Instant::now() + PUSH_DEBOUNCE);
        self.status_message = message;
    }

    /// Reload shared sync document, rescan this machine, merge, and save immediately.
    fn refresh(&mut self) {
        if !self.has_sync_target() {
            self.status_message =
                "Set a sync file path in Settings, or sign in to LuxSync Cloud.".into();
            self.dialog = Some(Dialog::Settings);
            return;
        }
        let label = self.sync_target_label();
        self.persist_config();

        if self.flush_pending_sync(true) {
            let count = self.sync.packages.len();
            let apps = self
                .entries
                .iter()
                .filter(|e| e.kind == PackageKind::Application)
                .count();
            self.status_message =
                format!("Refreshed — {count} packages ({apps} apps) · {label}");
        }
    }

    fn poll_cloud_sign_in(&mut self, ctx: &egui::Context) {
        let result = match self.cloud_sign_in_rx.as_ref() {
            None => return,
            Some(rx) => rx.try_recv(),
        };
        match result {
            Ok(Ok(msg)) => {
                self.cloud_sign_in_rx = None;
                self.status_message = msg;
                if self.has_sync_target() {
                    self.refresh();
                }
            }
            Ok(Err(err)) => {
                self.cloud_sign_in_rx = None;
                self.status_message = format!("Cloud sign-in failed: {err}");
            }
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.cloud_sign_in_rx = None;
                self.status_message = "Cloud sign-in failed: background task ended.".into();
            }
        }
    }

    fn tick_auto_sync(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let mut next_wake: Option<Duration> = None;

        if let Some(due) = self.pending_push_at {
            if now >= due {
                let _ = self.flush_pending_sync(false);
            } else {
                next_wake = Some(due.saturating_duration_since(now));
            }
        }

        if !self.initial_auto_sync_done {
            let due_at = self.started_at + STARTUP_SYNC_DELAY;
            if now >= due_at {
                self.initial_auto_sync_done = true;
                if self.has_sync_target() {
                    self.refresh();
                } else {
                    self.last_auto_sync = Some(now);
                }
            } else {
                let wait = due_at.saturating_duration_since(now);
                next_wake = Some(next_wake.map_or(wait, |w| w.min(wait)));
                if let Some(wait) = next_wake {
                    ctx.request_repaint_after(wait);
                }
                return;
            }
        }

        let interval = self.config.sync_frequency.interval();
        let last = self.last_auto_sync.unwrap_or(self.started_at);
        let next = last + interval;
        if now >= next {
            if self.has_sync_target() {
                self.refresh();
            } else {
                self.last_auto_sync = Some(now);
            }
            next_wake = Some(next_wake.map_or(interval, |w| w.min(interval)));
        } else {
            let wait = next.saturating_duration_since(now);
            next_wake = Some(next_wake.map_or(wait, |w| w.min(wait)));
        }

        if let Some(wait) = next_wake {
            ctx.request_repaint_after(wait);
        }
    }

    fn tick_autostart_check(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_autostart_check);
        if elapsed < AUTOSTART_RECHECK {
            ctx.request_repaint_after(AUTOSTART_RECHECK - elapsed);
            return;
        }
        self.last_autostart_check = now;
        if let Err(err) = config::ensure_autostart(self.config.launch_at_startup) {
            self.status_message = format!("Autostart recheck failed: {err:#}");
        }
        ctx.request_repaint_after(AUTOSTART_RECHECK);
    }

    fn apply_launch_at_startup(&mut self, enabled: bool) {
        self.config.launch_at_startup = enabled;
        match config::set_autostart(enabled) {
            Ok(()) => {
                let _ = self.persist_config();
                self.last_autostart_check = Instant::now();
                self.status_message = if enabled {
                    "Launch at startup enabled.".into()
                } else {
                    "Launch at startup disabled.".into()
                };
            }
            Err(err) => {
                // Roll back checkbox so UI matches reality.
                self.config.launch_at_startup = !enabled;
                self.status_message = format!("Could not update autostart: {err:#}");
            }
        }
    }

    fn apply_sync_path(&mut self, path: PathBuf) {
        self.sync_path_text = path.display().to_string();
        if self.persist_config() {
            self.reload_sync_file();
        }
    }

    fn acknowledge(&mut self, key: &str) {
        acknowledge_package(&mut self.sync, key, self.config.machine_id);
        self.recompute_diff();
        self.mark_pending_push();
        self.status_message = "Acknowledged — sync pending.".into();
    }

    fn open_ignore_dialog(&mut self, entry: &DiffEntry) {
        self.dialog = Some(Dialog::Ignore {
            key: entry.key.clone(),
            name: entry.name.clone(),
        });
    }

    fn open_notes_dialog(&mut self, entry: &DiffEntry) {
        self.notes_draft = entry.notes.clone();
        self.dialog = Some(Dialog::Notes {
            key: entry.key.clone(),
            name: entry.name.clone(),
        });
    }

    fn apply_ignore_here(&mut self, key: &str, name: &str) {
        ignore_package_here(&mut self.sync, key, self.config.machine_id);
        self.dialog = None;
        self.recompute_diff();
        self.mark_pending_push();
        self.status_message = format!("Ignored {name} on this computer — sync pending.");
    }

    fn apply_ignore_globally(&mut self, key: &str, name: &str) {
        ignore_package_globally(&mut self.sync, key, self.config.machine_id);
        self.dialog = None;
        self.recompute_diff();
        self.mark_pending_push();
        self.status_message = format!("Ignored {name} on all computers — sync pending.");
    }

    fn apply_unignore(&mut self, key: &str, name: &str) {
        unignore_package(&mut self.sync, key, self.config.machine_id);
        self.recompute_diff();
        self.mark_pending_push();
        self.status_message = format!("Stopped ignoring {name} — sync pending.");
    }

    fn save_notes(&mut self, key: &str, name: &str) {
        set_package_notes(&mut self.sync, key, self.notes_draft.clone());
        self.dialog = None;
        self.recompute_diff();
        self.mark_pending_push();
        self.status_message = format!("Saved notes for {name} — sync pending.");
    }

    fn passes_machine_filter(&self, entry: &DiffEntry) -> bool {
        if self.machine_filter.is_empty() {
            return true;
        }
        // Selected machines: package must appear in states on ANY of them.
        self.sync
            .packages
            .get(&entry.key)
            .is_some_and(|pkg| {
                self.machine_filter
                    .iter()
                    .any(|id| pkg.states.contains_key(id))
            })
    }

    fn passes_manager_filter(&self, entry: &DiffEntry) -> bool {
        self.manager_filter.is_empty() || self.manager_filter.contains(&entry.manager)
    }

    fn passes_extra_filters(&self, entry: &DiffEntry) -> bool {
        self.passes_machine_filter(entry)
            && self.passes_manager_filter(entry)
            && (!self.notes_only || !entry.notes.trim().is_empty())
    }

    fn passes_common_filters(&self, entry: &DiffEntry) -> bool {
        let status_ok = match self.filter {
            FilterTab::Favorites => entry.favorite,
            other => other.matches(entry.status),
        };
        if !status_ok || !self.kind_filter.matches(entry.kind) || !self.passes_extra_filters(entry)
        {
            return false;
        }
        let q = self.search.to_lowercase();
        if q.is_empty() {
            return true;
        }
        entry.name.to_lowercase().contains(&q)
            || entry
                .display_name
                .as_deref()
                .is_some_and(|n| n.to_lowercase().contains(&q))
            || entry.manager.as_str().contains(&q)
            || entry.kind.as_str().contains(&q)
            || entry.key.to_lowercase().contains(&q)
            || entry.notes.to_lowercase().contains(&q)
    }

    fn filtered_entries(&self) -> Vec<&DiffEntry> {
        let mut entries: Vec<&DiffEntry> = self
            .entries
            .iter()
            .filter(|e| self.passes_common_filters(e))
            .collect();
        match self.sort_mode {
            SortMode::Name => {
                entries.sort_by(|a, b| {
                    a.display_title()
                        .cmp(b.display_title())
                        .then(a.name.cmp(&b.name))
                });
            }
            SortMode::Installed => {
                // Newest first; packages without a date sort last.
                entries.sort_by(|a, b| match (a.installed_at, b.installed_at) {
                    (Some(aa), Some(bb)) => bb
                        .cmp(&aa)
                        .then(a.display_title().cmp(b.display_title())),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => a.display_title().cmp(b.display_title()),
                });
            }
        }
        entries
    }

    /// Apply LuxSync-started install timestamps once packages appear locally.
    fn apply_pending_install_times(&mut self) {
        if self.pending_install_at.is_empty() {
            return;
        }
        let machine_id = self.config.machine_id;
        let mut applied = Vec::new();
        for (key, when) in &self.pending_install_at {
            let Some(pkg) = self.sync.packages.get_mut(key) else {
                continue;
            };
            let Some(state) = pkg.states.get_mut(&machine_id) else {
                continue;
            };
            if state.installed_at.is_none() {
                state.installed_at = Some(*when);
            }
            state.updated_at = Some(*when);
            applied.push(key.clone());
        }
        for key in applied {
            self.pending_install_at.remove(&key);
        }
    }

    fn count_for_status(&self, tab: FilterTab) -> usize {
        // New/Missing badges show totals across all kinds.
        let ignore_kind = matches!(tab, FilterTab::New | FilterTab::Missing);
        self.entries
            .iter()
            .filter(|e| {
                let status_ok = match tab {
                    FilterTab::Favorites => e.favorite,
                    other => other.matches(e.status),
                };
                status_ok
                    && (ignore_kind || self.kind_filter.matches(e.kind))
                    && self.passes_extra_filters(e)
            })
            .count()
    }

    fn count_for_kind(&self, kind: KindFilter) -> usize {
        self.entries
            .iter()
            .filter(|e| {
                let status_ok = match self.filter {
                    FilterTab::Favorites => e.favorite,
                    other => other.matches(e.status),
                };
                status_ok && kind.matches(e.kind) && self.passes_extra_filters(e)
            })
            .count()
    }

    fn machine_filter_button_label(&self) -> String {
        if self.machine_filter.is_empty() {
            return "All computers".into();
        }
        let mut names: Vec<&str> = self
            .machine_filter
            .iter()
            .filter_map(|id| self.sync.machines.get(id).map(|m| m.name.as_str()))
            .collect();
        names.sort_unstable();
        if names.is_empty() {
            format!("{} selected", self.machine_filter.len())
        } else if names.len() <= 2 {
            names.join(", ")
        } else {
            format!("{} computers", names.len())
        }
    }

    fn toggle_favorite(&mut self, key: &str, currently: bool) {
        set_package_favorite(&mut self.sync, key, !currently);
        self.recompute_diff();
        self.mark_pending_push();
        self.status_message = if currently {
            "Removed from favorites — sync pending.".into()
        } else {
            "Added to favorites — sync pending.".into()
        };
    }

    fn show_dialogs(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog.clone() else {
            return;
        };

        match dialog {
            Dialog::Ignore { key, name } => {
                let mut open = true;
                egui::Window::new("Ignore package")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.label(format!("Hide “{name}” from the normal lists?"));
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("This computer only — other machines can still see it.")
                                .small()
                                .weak(),
                        );
                        if ui
                            .add_sized(
                                [ui.available_width(), 28.0],
                                egui::Button::new("Ignore on this computer"),
                            )
                            .clicked()
                        {
                            self.apply_ignore_here(&key, &name);
                        }
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("All computers — hides it everywhere via the sync file.")
                                .small()
                                .weak(),
                        );
                        if ui
                            .add_sized(
                                [ui.available_width(), 28.0],
                                egui::Button::new("Ignore on all computers"),
                            )
                            .clicked()
                        {
                            self.apply_ignore_globally(&key, &name);
                        }
                        ui.add_space(10.0);
                        if ui.button("Cancel").clicked() {
                            self.dialog = None;
                        }
                    });
                if !open {
                    self.dialog = None;
                }
            }
            Dialog::Notes { key, name } => {
                let mut open = true;
                egui::Window::new(format!("Notes — {name}"))
                    .open(&mut open)
                    .collapsible(false)
                    .default_size(Vec2::new(520.0, 360.0))
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.label(
                            RichText::new("Markdown supported (headings, lists, bold, links).")
                                .small()
                                .weak(),
                        );
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .max_height(220.0)
                            .show(ui, |ui| {
                                // Plain markdown source — no CommonMarkViewer / live styling while editing.
                                ui.add(
                                    egui::TextEdit::multiline(&mut self.notes_draft)
                                        .desired_width(f32::INFINITY)
                                        .desired_rows(12)
                                        .code_editor()
                                        .hint_text("Why install this? Setup notes? …"),
                                );
                            });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("Save notes").clicked() {
                                self.save_notes(&key, &name);
                            }
                            if ui.button("Cancel").clicked() {
                                self.dialog = None;
                            }
                            if ui.button("Clear").clicked() {
                                self.notes_draft.clear();
                            }
                        });
                    });
                if !open {
                    self.dialog = None;
                }
            }
            Dialog::OpenUrl { name, url } => {
                let mut open = true;
                let usable = install::url_is_usable(&url);
                egui::Window::new("Open external link?")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .default_width(480.0)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.label(format!(
                            "This will open an external page for “{name}” in your browser:"
                        ));
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(RichText::new(&url).monospace().small()).wrap(),
                        );
                        if !usable {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(
                                    "This URL looks invalid or redacted (for example with * placeholders), so it probably won’t open.",
                                )
                                .color(Color32::from_rgb(180, 100, 40))
                                .small(),
                            );
                        }
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if usable && ui.button("Open in browser").clicked() {
                                match install::open_url(&url) {
                                    Ok(()) => {
                                        self.status_message = format!("Opened {url}");
                                        self.dialog = None;
                                    }
                                    Err(err) => {
                                        self.status_message = format!("{err:#}");
                                    }
                                }
                            }
                            if ui.button("Copy URL").clicked() {
                                ui.ctx().copy_text(url.clone());
                                self.status_message = format!("Copied: {url}");
                            }
                            if ui.button("Close").clicked() {
                                self.dialog = None;
                            }
                        });
                    });
                if !open {
                    self.dialog = None;
                }
            }
            Dialog::InstallCommand { name, cmd } => {
                let mut open = true;
                egui::Window::new("Install command")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .default_width(480.0)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.label(format!("Install command for “{name}”:"));
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(RichText::new(&cmd).monospace()).wrap(),
                        );
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if ui.button("Copy").clicked() {
                                ui.ctx().copy_text(cmd.clone());
                                self.status_message = format!("Copied: {cmd}");
                            }
                            if ui.button("Close").clicked() {
                                self.dialog = None;
                            }
                        });
                    });
                if !open {
                    self.dialog = None;
                }
            }
            Dialog::Settings => {
                let mut open = true;
                let mut browse = false;
                let mut close = false;
                egui::Window::new("Settings")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .default_width(520.0)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.label(RichText::new("This computer").strong());
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label("Machine name");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.machine_name_text)
                                        .desired_width(260.0),
                                )
                                .changed()
                            {
                                let _ = self.persist_config();
                            }
                        });
                        ui.label(
                            RichText::new(format!("id {}", self.config.machine_id))
                                .small()
                                .weak(),
                        );

                        ui.add_space(14.0);
                        ui.label(RichText::new("Sync file").strong());
                        ui.label(
                            RichText::new(
                                "Shared JSON used across your computers (syncs a few minutes after edits, or immediately on Refresh).",
                            )
                            .small()
                            .weak(),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.sync_path_text)
                                    .desired_width(360.0)
                                    .hint_text("/path/to/shared/luxsync.json"),
                            );
                            if ui.button("Browse…").clicked() {
                                browse = true;
                            }
                        });

                        ui.add_space(14.0);
                        ui.label(RichText::new("LuxSync Cloud").strong());
                        if let Some(backend) = sync_store::cloud_backend() {
                            let account = backend.account_status();
                            ui.label(
                                RichText::new(format!("Current plan: {}", account.label))
                                    .small()
                                    .weak(),
                            );
                            if account.entitled {
                                ui.label(
                                    RichText::new("Cloud sync is active for this account.")
                                        .small()
                                        .weak(),
                                );
                            } else if !account.signed_in {
                                ui.label(
                                    RichText::new(
                                        "Sign in to use hosted sync (requires an active subscription).",
                                    )
                                    .small()
                                    .weak(),
                                );
                            }
                            ui.horizontal(|ui| {
                                if account.can_manage_subscription
                                    && ui.button("Manage subscription").clicked()
                                {
                                    match backend.manage_subscription() {
                                        Ok(()) => {
                                            self.status_message =
                                                "Opened subscription portal in your browser.".into()
                                        }
                                        Err(err) => {
                                            self.status_message =
                                                format!("Could not open subscription portal: {err:#}")
                                        }
                                    }
                                }
                                if account.entitled {
                                    if ui.button("Sign out of cloud").clicked() {
                                        if self.dirty {
                                            let _ = self.flush_pending_sync(false);
                                        }
                                        match backend.sign_out() {
                                            Ok(()) => {
                                                self.status_message =
                                                    "Signed out of LuxSync Cloud.".into()
                                            }
                                            Err(err) => {
                                                self.status_message =
                                                    format!("Cloud sign-out failed: {err:#}")
                                            }
                                        }
                                    }
                                } else if ui.button("Sign in to LuxSync Cloud…").clicked() {
                                    if self.cloud_sign_in_rx.is_some() {
                                        self.status_message =
                                            "Sign-in already in progress — finish in your browser."
                                                .into();
                                    } else {
                                        let backend = backend.clone();
                                        let (tx, rx) = mpsc::channel();
                                        self.cloud_sign_in_rx = Some(rx);
                                        self.status_message =
                                            "Opening browser to sign in — leave LuxSync open…"
                                                .into();
                                        std::thread::spawn(move || {
                                            let msg = backend.sign_in().map(|()| {
                                                "Signed in to LuxSync Cloud.".to_string()
                                            });
                                            let _ = tx.send(
                                                msg.map_err(|err| format!("{err:#}")),
                                            );
                                        });
                                    }
                                }
                            });
                        } else {
                            ui.label(
                                RichText::new(
                                    "Hosted cloud sync is a commercial add-on. This open-source build uses a local sync file only (for example via Syncthing or Dropbox).",
                                )
                                .small()
                                .weak(),
                            );
                        }

                        ui.add_space(14.0);
                        ui.label(RichText::new("Background").strong());
                        ui.label(
                            RichText::new(
                                "First automatic sync runs about 5 minutes after LuxSync starts, then on the schedule below.",
                            )
                            .small()
                            .weak(),
                        );
                        ui.add_space(4.0);
                        let mut launch = self.config.launch_at_startup;
                        if ui
                            .checkbox(&mut launch, "Launch LuxSync when I log in")
                            .changed()
                        {
                            self.apply_launch_at_startup(launch);
                        }
                        ui.horizontal(|ui| {
                            ui.label("Auto-sync");
                            let mut freq = self.config.sync_frequency;
                            egui::ComboBox::from_id_salt("sync_frequency")
                                .selected_text(freq.label())
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut freq,
                                        SyncFrequency::Hourly,
                                        SyncFrequency::Hourly.label(),
                                    );
                                    ui.selectable_value(
                                        &mut freq,
                                        SyncFrequency::Daily,
                                        SyncFrequency::Daily.label(),
                                    );
                                });
                            if freq != self.config.sync_frequency {
                                self.config.sync_frequency = freq;
                                let _ = self.persist_config();
                            }
                        });

                        ui.add_space(14.0);
                        if ui.button("Close").clicked() {
                            close = true;
                        }
                    });

                if browse {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("JSON", &["json"])
                        .set_file_name("luxsync.json")
                        .save_file()
                    {
                        self.apply_sync_path(path);
                    }
                }

                if close || !open {
                    let previous = self.config.sync_path.clone();
                    let _ = self.persist_config();
                    if self.config.sync_path != previous {
                        self.reload_sync_file();
                    }
                    self.dialog = None;
                }
            }
        }
    }
}

impl eframe::App for LuxSyncApp {
    fn on_exit(&mut self) {
        if self.dirty {
            let _ = self.flush_pending_sync(false);
        }
        let _ = self.persist_config();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_cloud_sign_in(&ctx);
        self.tick_auto_sync(&ctx);
        self.tick_autostart_check(&ctx);
        self.show_dialogs(&ctx);

        egui::Panel::top("luxsync_top").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.heading(RichText::new("LuxSync").strong());
                ui.label(RichText::new("Linux software sync").weak());
                let machine = self.machine_name_text.trim();
                if !machine.is_empty() {
                    ui.label(RichText::new(format!("· {machine}")).weak());
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if settings_button(ui).clicked() {
                        self.dialog = Some(Dialog::Settings);
                    }
                    if refresh_button(ui, &self.refresh_icon).clicked() {
                        self.refresh();
                    }
                    if self.dirty {
                        let label = if let Some(due) = self.pending_push_at {
                            let secs = due.saturating_duration_since(Instant::now()).as_secs();
                            if secs >= 60 {
                                format!("Pending ~{}m", (secs + 59) / 60)
                            } else {
                                format!("Pending ~{secs}s")
                            }
                        } else {
                            "Unsaved".into()
                        };
                        ui.colored_label(Color32::from_rgb(200, 140, 40), label);
                    }
                });
            });
            ui.label(RichText::new(&self.status_message).small());
            ui.add_space(4.0);
        });

        egui::Panel::top("luxsync_tabs").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Status").small().weak());
                for tab in [
                    FilterTab::New,
                    FilterTab::Missing,
                    FilterTab::Updates,
                    FilterTab::Installed,
                    FilterTab::Favorites,
                    FilterTab::Ignored,
                    FilterTab::All,
                ] {
                    let label = match tab {
                        FilterTab::New | FilterTab::Missing => {
                            format!("{} ({})", tab.label(), self.count_for_status(tab))
                        }
                        _ => tab.label().to_string(),
                    };
                    ui.selectable_value(&mut self.filter, tab, label);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Kind").small().weak());
                for kind in [
                    KindFilter::Applications,
                    KindFilter::System,
                    KindFilter::Libraries,
                    KindFilter::Other,
                    KindFilter::All,
                ] {
                    let count = self.count_for_kind(kind);
                    ui.selectable_value(
                        &mut self.kind_filter,
                        kind,
                        format!("{} ({count})", kind.label()),
                    );
                }
                ui.separator();
                ui.label("Search");
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .desired_width(160.0)
                        .hint_text("filter…"),
                );
                ui.separator();
                ui.label(RichText::new("Sort").small().weak());
                for mode in [SortMode::Name, SortMode::Installed] {
                    ui.selectable_value(&mut self.sort_mode, mode, mode.label());
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Filter").small().weak());
                ui.label(RichText::new("Computer").small());
                let computer_label = self.machine_filter_button_label();
                ui.menu_button(computer_label, |ui| {
                    let all_selected = self.machine_filter.is_empty();
                    if ui.selectable_label(all_selected, "All computers").clicked() {
                        self.machine_filter.clear();
                    }
                    let mut machines: Vec<(Uuid, String)> = self
                        .sync
                        .machines
                        .iter()
                        .map(|(id, m)| (*id, m.name.clone()))
                        .collect();
                    machines.sort_by(|a, b| a.1.cmp(&b.1));
                    for (id, name) in machines {
                        let mut checked = self.machine_filter.contains(&id);
                        if ui.checkbox(&mut checked, name).changed() {
                            if checked {
                                self.machine_filter.insert(id);
                            } else {
                                self.machine_filter.remove(&id);
                            }
                        }
                    }
                });
                ui.separator();
                ui.label(RichText::new("Type").small());
                let managers_all = self.manager_filter.is_empty();
                if ui.selectable_label(managers_all, "All").clicked() {
                    self.manager_filter.clear();
                }
                for manager in [
                    PackageManager::Apt,
                    PackageManager::Snap,
                    PackageManager::Flatpak,
                ] {
                    let selected = self.manager_filter.contains(&manager);
                    if ui
                        .selectable_label(selected, manager.as_str())
                        .clicked()
                    {
                        if selected {
                            self.manager_filter.remove(&manager);
                        } else {
                            self.manager_filter.insert(manager);
                        }
                    }
                }
                ui.separator();
                ui.toggle_value(&mut self.notes_only, "Has notes");
            });
        });

        egui::CentralPanel::default().show(ui, |ui| {
            let rows: Vec<DiffEntry> = self.filtered_entries().into_iter().cloned().collect();
            if rows.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(RichText::new("Nothing in this view.").weak());
                    ui.label(
                        RichText::new("Try All kinds, Ignored, or tap Refresh.")
                            .small()
                            .weak(),
                    );
                });
                return;
            }

            let group_by_kind = self.kind_filter == KindFilter::All;
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if group_by_kind {
                        for kind in [
                            PackageKind::Application,
                            PackageKind::Other,
                            PackageKind::Library,
                            PackageKind::System,
                        ] {
                            let group: Vec<&DiffEntry> =
                                rows.iter().filter(|e| e.kind == kind).collect();
                            if group.is_empty() {
                                continue;
                            }
                            section_header(ui, kind.label(), group.len());
                            for entry in group {
                                self.package_row(ui, entry);
                                ui.add_space(4.0);
                            }
                            ui.add_space(8.0);
                        }
                    } else {
                        for manager in [
                            PackageManager::Apt,
                            PackageManager::Snap,
                            PackageManager::Flatpak,
                        ] {
                            let group: Vec<&DiffEntry> =
                                rows.iter().filter(|e| e.manager == manager).collect();
                            if group.is_empty() {
                                continue;
                            }
                            section_header(ui, manager.as_str(), group.len());
                            for entry in group {
                                self.package_row(ui, entry);
                                ui.add_space(4.0);
                            }
                            ui.add_space(8.0);
                        }
                    }
                });
        });
    }
}

impl LuxSyncApp {
    fn package_row(&mut self, ui: &mut egui::Ui, entry: &DiffEntry) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        if star_button(ui, entry.favorite).clicked() {
                            let key = entry.key.clone();
                            let favorite = entry.favorite;
                            self.toggle_favorite(&key, favorite);
                        }
                        ui.strong(entry.display_title());
                        if entry.display_name.is_some() {
                            ui.label(RichText::new(&entry.name).small().weak());
                        }
                        ui.label(
                            RichText::new(entry.manager.as_str())
                                .small()
                                .color(Color32::from_rgb(120, 160, 200)),
                        );
                        ui.label(
                            RichText::new(kind_short(entry.kind))
                                .small()
                                .color(kind_color(entry.kind)),
                        );
                        ui.label(
                            RichText::new(status_label(entry.status))
                                .small()
                                .color(status_color(entry.status)),
                        );
                        if entry.ignored_globally {
                            ui.label(
                                RichText::new("all machines")
                                    .small()
                                    .color(Color32::from_rgb(180, 120, 120)),
                            );
                        }
                    });
                    ui.horizontal(|ui| {
                        if let Some(v) = &entry.local_version {
                            ui.label(format!("local {v}"));
                        } else {
                            ui.label("not installed here");
                        }
                        if let Some(v) = &entry.newest_version {
                            let machine = entry
                                .newest_machine_name
                                .as_deref()
                                .unwrap_or("another machine");
                            ui.label(format!("· newest {v} on {machine}"));
                        }
                        ui.label(format!("· {} machine(s)", entry.machine_count));
                    });
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    ui.vertical(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mut open_ignore = false;
                            let mut open_notes = false;
                            let mut do_unignore = false;
                            let mut do_ack = false;
                            let mut open_install_cmd = false;

                            let cmd = install::install_command(entry.manager, &entry.name);

                            // Painted three-dot menu (avoids missing-glyph □ for "⋮")
                            let menu_response = more_options_button(ui);
                            egui::Popup::menu(&menu_response).show(|ui| {
                                if ui
                                    .button("View install command")
                                    .on_hover_text(&cmd)
                                    .clicked()
                                {
                                    open_install_cmd = true;
                                    ui.close();
                                }

                                ui.separator();

                                if entry.status == PackageStatus::Ignored {
                                    if ui.button("Stop ignoring").clicked() {
                                        do_unignore = true;
                                        ui.close();
                                    }
                                } else if ui.button("Ignore…").clicked() {
                                    open_ignore = true;
                                    ui.close();
                                }

                                if ui.button("Notes…").clicked() {
                                    open_notes = true;
                                    ui.close();
                                }

                                if entry.status == PackageStatus::New
                                    && ui.button("Got it").clicked()
                                {
                                    do_ack = true;
                                    ui.close();
                                }
                            });

                            if let Some(url) = install::package_store_url(entry) {
                                if ui.button("View page").on_hover_text(&url).clicked() {
                                    self.dialog = Some(Dialog::OpenUrl {
                                        name: entry.name.clone(),
                                        url,
                                    });
                                }
                            }

                            let can_install = matches!(
                                entry.status,
                                PackageStatus::New
                                    | PackageStatus::Missing
                                    | PackageStatus::UpdateAvailable
                            );
                            if can_install && ui.button("Install…").clicked() {
                                let key = entry.key.clone();
                                acknowledge_package(
                                    &mut self.sync,
                                    &key,
                                    self.config.machine_id,
                                );
                                match install::open_install_terminal(entry.manager, &entry.name)
                                {
                                    Ok(()) => {
                                        if !mark_install_action(
                                            &mut self.sync,
                                            &key,
                                            self.config.machine_id,
                                        ) {
                                            self.pending_install_at.insert(key, Utc::now());
                                        }
                                        self.status_message =
                                            format!("Opened terminal for {}", entry.name);
                                    }
                                    Err(err) => {
                                        ui.ctx().copy_text(cmd.clone());
                                        self.status_message = format!(
                                            "{err:#} — install command copied instead"
                                        );
                                    }
                                }
                                self.recompute_diff();
                                self.mark_pending_push();
                            }

                            if open_install_cmd {
                                self.dialog = Some(Dialog::InstallCommand {
                                    name: entry.name.clone(),
                                    cmd: cmd.clone(),
                                });
                            }
                            if open_ignore {
                                self.open_ignore_dialog(entry);
                            }
                            if open_notes {
                                self.open_notes_dialog(entry);
                            }
                            if do_unignore {
                                let key = entry.key.clone();
                                let name = entry.name.clone();
                                self.apply_unignore(&key, &name);
                            }
                            if do_ack {
                                let key = entry.key.clone();
                                self.acknowledge(&key);
                            }
                        });
                        if let Some(label) = entry.installed_on_label() {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(RichText::new(label).small().weak());
                                },
                            );
                        }
                    });
                });
            });

            if !entry.notes.trim().is_empty() {
                ui.add_space(4.0);
                ui.separator();
                let expanded = self.expanded_notes.contains(&entry.key);
                let preview = note_preview(&entry.notes, 3);
                let needs_expand = note_line_count(&entry.notes) > 3;

                if expanded {
                    let rendered = notes_markdown_for_display(&entry.notes);
                    CommonMarkViewer::new().show(ui, &mut self.markdown_cache, &rendered);
                    if ui.small_button("Hide notes").clicked() {
                        self.expanded_notes.remove(&entry.key);
                    }
                } else {
                    let rendered = notes_markdown_for_display(&preview);
                    CommonMarkViewer::new().show(ui, &mut self.markdown_cache, &rendered);
                    if needs_expand && ui.small_button("View notes").clicked() {
                        self.expanded_notes.insert(entry.key.clone());
                    }
                }
            }
        });
    }
}

fn more_options_button(ui: &mut egui::Ui) -> egui::Response {
    let size = egui::vec2(22.0, 22.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let visuals = ui.style().interact(&response);
    if ui.is_rect_visible(rect) {
        if response.hovered() || response.highlighted() || response.has_focus() {
            ui.painter()
                .rect_filled(rect.expand(1.0), 4.0, visuals.weak_bg_fill);
        }
        let color = visuals.fg_stroke.color;
        let center = rect.center();
        let radius = 1.5;
        let gap = 4.0;
        for dy in [-gap, 0.0, gap] {
            ui.painter()
                .circle_filled(egui::pos2(center.x, center.y + dy), radius, color);
        }
    }
    response.on_hover_text("More options")
}

fn refresh_button(ui: &mut egui::Ui, icon_tex: &egui::TextureHandle) -> egui::Response {
    let icon = 18.0;
    let gap = 5.0;
    let pad_x = 8.0;
    let height = 26.0;
    let font_id = egui::TextStyle::Body.resolve(ui.style());
    let text = "Refresh";
    let text_width = ui
        .painter()
        .layout_no_wrap(text.into(), font_id.clone(), Color32::WHITE)
        .size()
        .x;
    let size = egui::vec2(pad_x + icon + gap + text_width + pad_x, height);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let visuals = ui.style().interact(&response);
    if ui.is_rect_visible(rect) {
        if response.hovered() || response.highlighted() || response.has_focus() {
            ui.painter().rect_filled(rect, 4.0, visuals.weak_bg_fill);
        }
        let color = visuals.fg_stroke.color;
        let icon_center = egui::pos2(rect.left() + pad_x + icon * 0.5, rect.center().y);
        let icon_rect = egui::Rect::from_center_size(icon_center, egui::vec2(icon, icon));
        ui.painter().image(
            icon_tex.id(),
            icon_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            color,
        );
        ui.painter().text(
            egui::pos2(rect.left() + pad_x + icon + gap, rect.center().y),
            Align2::LEFT_CENTER,
            text,
            font_id,
            color,
        );
    }
    response.on_hover_text("Reload sync file and rescan this computer")
}

fn settings_button(ui: &mut egui::Ui) -> egui::Response {
    let size = egui::vec2(26.0, 26.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let visuals = ui.style().interact(&response);
    if ui.is_rect_visible(rect) {
        if response.hovered() || response.highlighted() || response.has_focus() {
            ui.painter()
                .rect_filled(rect.expand(1.0), 4.0, visuals.weak_bg_fill);
        }
        let color = visuals.fg_stroke.color;
        let center = rect.center();
        let outer = 7.0;
        let inner = 2.6;
        let tooth = 2.2;
        // Cog teeth
        for i in 0..6 {
            let a = i as f32 * std::f32::consts::PI / 3.0;
            let mid = egui::pos2(center.x + outer * a.cos(), center.y + outer * a.sin());
            let ortho = a + std::f32::consts::FRAC_PI_2;
            let w = 1.7;
            let p1 = egui::pos2(mid.x + w * ortho.cos(), mid.y + w * ortho.sin());
            let p2 = egui::pos2(mid.x - w * ortho.cos(), mid.y - w * ortho.sin());
            let base = egui::pos2(
                center.x + (outer - tooth) * a.cos(),
                center.y + (outer - tooth) * a.sin(),
            );
            let b1 = egui::pos2(base.x + w * ortho.cos(), base.y + w * ortho.sin());
            let b2 = egui::pos2(base.x - w * ortho.cos(), base.y - w * ortho.sin());
            ui.painter().add(egui::Shape::convex_polygon(
                vec![b1, p1, p2, b2],
                color,
                egui::Stroke::NONE,
            ));
        }
        ui.painter()
            .circle_filled(center, outer - tooth + 0.8, color);
        ui.painter().circle_filled(
            center,
            inner,
            ui.visuals().widgets.inactive.bg_fill,
        );
        // Ensure hole contrasts on dark/light by using window fill when available.
        ui.painter()
            .circle_filled(center, inner, ui.visuals().extreme_bg_color);
    }
    response.on_hover_text("Settings")
}

fn star_button(ui: &mut egui::Ui, favorited: bool) -> egui::Response {
    let size = egui::vec2(18.0, 18.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact(&response);
        if response.hovered() || response.highlighted() {
            ui.painter()
                .rect_filled(rect.expand(1.0), 4.0, visuals.weak_bg_fill);
        }
        let fill = if favorited {
            Color32::from_rgb(230, 180, 60)
        } else {
            Color32::TRANSPARENT
        };
        let stroke_color = if favorited {
            Color32::from_rgb(200, 150, 40)
        } else {
            visuals.fg_stroke.color
        };
        let center = rect.center();
        let points = star_points(center, 7.0, 3.2);
        if favorited {
            // Star is concave; fill via triangles from the center.
            for i in 0..points.len() {
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![center, points[i], points[(i + 1) % points.len()]],
                    fill,
                    egui::Stroke::NONE,
                ));
            }
        }
        ui.painter().add(egui::Shape::closed_line(
            points,
            egui::Stroke::new(1.2, stroke_color),
        ));
    }
    response.on_hover_text(if favorited {
        "Remove from favorites"
    } else {
        "Add to favorites"
    })
}

fn star_points(center: egui::Pos2, outer_r: f32, inner_r: f32) -> Vec<egui::Pos2> {
    let mut points = Vec::with_capacity(10);
    for i in 0..10 {
        let angle = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
        let r = if i % 2 == 0 { outer_r } else { inner_r };
        points.push(egui::pos2(
            center.x + r * angle.cos(),
            center.y + r * angle.sin(),
        ));
    }
    points
}

fn note_line_count(notes: &str) -> usize {
    notes.lines().count().max(1)
}

fn note_preview(notes: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = notes.lines().collect();
    if lines.len() <= max_lines {
        return notes.to_string();
    }
    let mut out = lines[..max_lines].join("\n");
    out.push_str("\n…");
    out
}

/// egui_commonmark renders CommonMark soft-breaks as spaces, so single newlines
/// collapse onto one line. Turn those into hard breaks for note display.
fn notes_markdown_for_display(notes: &str) -> String {
    let mut out = String::with_capacity(notes.len().saturating_add(notes.len() / 8));
    let mut lines = notes.split('\n').peekable();
    while let Some(line) = lines.next() {
        out.push_str(line);
        if lines.peek().is_some() {
            if !line.is_empty() && !line.ends_with("  ") {
                out.push_str("  ");
            }
            out.push('\n');
        }
    }
    out
}

fn section_header(ui: &mut egui::Ui, title: &str, count: usize) {
    ui.add_space(4.0);
    ui.label(
        RichText::new(format!("{title}  ·  {count}"))
            .strong()
            .size(16.0),
    );
    ui.separator();
}

fn kind_short(kind: PackageKind) -> &'static str {
    match kind {
        PackageKind::Application => "app",
        PackageKind::System => "system",
        PackageKind::Library => "lib",
        PackageKind::Other => "other",
    }
}

fn kind_color(kind: PackageKind) -> Color32 {
    match kind {
        PackageKind::Application => Color32::from_rgb(90, 170, 130),
        PackageKind::System => Color32::from_rgb(180, 120, 90),
        PackageKind::Library => Color32::from_rgb(120, 130, 190),
        PackageKind::Other => Color32::from_rgb(140, 140, 140),
    }
}

fn status_label(status: PackageStatus) -> &'static str {
    match status {
        PackageStatus::New => "new",
        PackageStatus::Missing => "missing",
        PackageStatus::UpdateAvailable => "update",
        PackageStatus::Installed => "installed",
        PackageStatus::Ignored => "ignored",
    }
}

fn status_color(status: PackageStatus) -> Color32 {
    match status {
        PackageStatus::New => Color32::from_rgb(80, 170, 120),
        PackageStatus::Missing => Color32::from_rgb(200, 150, 60),
        PackageStatus::UpdateAvailable => Color32::from_rgb(80, 140, 220),
        PackageStatus::Installed => Color32::from_rgb(140, 140, 140),
        PackageStatus::Ignored => Color32::from_rgb(160, 100, 100),
    }
}

/// Tighten egui text/shape AA. Scale still comes from winit (no forced 1.0 ppp).
fn configure_visual_quality(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        style.visuals.text_options.font_hinting = true;
        // egui docs: sub-pixel binning also makes text look more blurry.
        style.visuals.text_options.subpixel_binning = false;
    });
    ctx.tessellation_options_mut(|tess| {
        tess.feathering = true;
        tess.feathering_size_in_pixels = 1.0;
        tess.round_text_to_pixels = true;
        tess.round_line_segments_to_pixels = true;
        tess.round_rects_to_pixels = true;
    });
}

pub fn run_gui() -> eframe::Result<()> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon.png"))
        .expect("app icon");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 720.0])
            .with_min_inner_size([800.0, 520.0])
            .with_title("LuxSync")
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        "LuxSync",
        options,
        Box::new(|cc| Ok(Box::new(LuxSyncApp::new(cc)))),
    )
}
