# Documentation

Current:

- [architecture.md](architecture.md): how the app is built, how a request travels, where data lives
- [testing.md](testing.md): the four kinds of checks and how to run each
- [releasing.md](releasing.md): making a release, how updates work, the release key
- [release-types.md](release-types.md): which version number goes up
- [../CONTRIBUTING.md](../CONTRIBUTING.md): setting up, checks before a pull request, changelog entries

History (kept because code comments cite them; they describe how things were decided, not how they are now):

- [history/rust-tauri-plan.md](history/rust-tauri-plan.md): the move from Electron and PostgreSQL to Tauri, a Rust
  core and SQLite
- [history/webview-spike.md](history/webview-spike.md): the measurements that chose Tauri, and its numbered findings
- [history/electron-to-tauri-updates.md](history/electron-to-tauri-updates.md): how Brevduva 0.11 (Electron) updates
  to today's releases
