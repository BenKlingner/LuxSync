# LuxSync

Sync installed Linux software (apt, snap, flatpak) across machines using a shared JSON file.

LuxSync is **local-first**: you point it at a `luxsync.json` file (for example in a Syncthing, Dropbox, or USB-synced folder). Each machine scans its packages, merges into that file, and shows what is new, missing, or outdated elsewhere.

## Features

- Scan apt, snap, and flatpak installs
- Shared sync file with per-machine state
- Diff view: New / Missing / Update / Installed / Ignored
- Favorites, Markdown notes, local/global ignore
- Desktop GUI (egui) plus `scan` and `diff` CLI commands
- Optional XDG autostart and scheduled refresh

## Build

```bash
cargo build --release
```

```bash
cargo run -- gui
cargo run -- scan --file /path/to/luxsync.json
cargo run -- diff --file /path/to/luxsync.json
```

## How sync works

1. Choose a sync file path in the GUI (or pass `--file` to the CLI).
2. Put that file in a folder shared with your other machines (Syncthing, cloud drive, etc.).
3. Run a scan on each machine; LuxSync merges package state into the same JSON document.

The on-disk format is versioned (`SYNC_FORMAT_VERSION` in the source). Older clients refuse newer format versions.

## Open source vs LuxSync Cloud

This repository is the **MIT-licensed open-source core**: scanners, diff, install helpers, GUI, and **file-based** sync via [`SyncStore`](src/sync_store.rs) / `FileSyncStore`.

**Hosted cloud sync, sign-in, and subscriptions are a separate commercial product** (LuxSync Cloud). That code is not in this repository. The public crate exposes a small seam (`SyncStore` plus an optional cloud backend registry) so Cloud builds can plug in without forking the core.

| Included here (OSS) | Not in this repo (commercial) |
| --- | --- |
| Local / shared-file sync | Hosted sync API |
| Full desktop + CLI | Clerk sign-in, Stripe billing |
| Package scan / diff / install | Neon-backed sync documents |

Enabling `--features cloud` on this crate alone does **not** ship proprietary cloud code; see the feature note in `Cargo.toml`.

Commercial Cloud development lives in a **private sibling repo** (`../luxsync-cloud`) that depends on this crate via path/`git` and registers a `CloudBackend` before calling `luxsync::run()`.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). By contributing you agree to the Developer Certificate of Origin (DCO).

## License

[MIT](LICENSE)
