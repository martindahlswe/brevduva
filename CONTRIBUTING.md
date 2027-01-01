# Contributing

Thanks for helping.

## How the code is laid out

Brevduva is a [Tauri](https://tauri.app) app: a Rust shell around a React UI in the system's web view. Mail,
calendars and contacts are handled by a Rust core on SQLite, which runs inside the app.
[docs/architecture.md](docs/architecture.md) explains how the parts fit together.

| Folder | What it is |
| --- | --- |
| `ui/` | the React UI: mail, calendar, contacts, tasks, settings, themes. `ui/src/embed.ts` is its bridge to the shell; its tests are in `ui/test/` |
| `src-tauri/` | the shell: windows, menus, tray, notifications, keychain, updater (`src/updater.rs`), packaging (`stage.mjs`), window checks (`checks/`) |
| `core/` | `brevduva-core` and its crates: IMAP, SMTP, CalDAV, CardDAV, Sieve, OpenPGP, S/MIME, Nextcloud, the local model, the SQLite store. It knows nothing about HTTP, Tauri or the UI (`scripts/check-core.sh` checks this) |
| `adapters/http/` | the routes and JSON the UI uses, on axum. Also run on its own as `brevduva-service` for tests |
| `adapters/tauri/` | answers the page's requests in-process, over the app's own URI scheme: no port, no token |
| `testing/` | throwaway mail, calendar and contacts servers for the checks (`pnpm test:up`) |
| `assets/` | the app and tray icons the shell builds in (`scripts/tray-icons.mjs` makes the tray PNGs) |
| `scripts/` | helpers, each described in its first lines (their tests are in `scripts/test/`): `version.mjs` (set and check the version), `notices.mjs` (third-party notices), `latest-json.mjs` (the updater's `latest.json`), `nix-source.mjs` (point Nix at a release), `check-core.sh`, `tray-icons.mjs` (the tray icons, drawn in a Chrome or Edge already on the computer) |
| `docs/` | [the documentation](docs/README.md) |
| `nix/`, `flake.nix` | the Nix package |

## Setting up

You need Node.js 22 or later (CI uses the version in `.nvmrc`), pnpm, git and Rust through rustup (it installs the
version `rust-toolchain.toml` names the first time you build), plus what [Tauri needs on your
system](https://tauri.app/start/prerequisites/). A Rust update is a pull request that changes only that file.

```bash
git clone https://github.com/martindahlswe/brevduva.git
cd brevduva
pnpm install
pnpm build                # the UI
node src-tauri/stage.mjs  # the app's resources: the UI build
cargo run                 # a development build
```

A development (debug) build keeps its data in `Brevduva (development)`, next to the installed app's folder. A test
app made with `node src-tauri/stage.mjs --bundle` uses `Brevduva Test`. Neither touches an installed Brevduva's data.

## Before opening a pull request

```bash
pnpm version:check
pnpm typecheck
pnpm test
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
bash scripts/check-core.sh
node src-tauri/stage.mjs --bundle   # when packaging changed
```

`pnpm test` also renders some of the UI's screens (`ui/test/components/`: React Testing Library on happy-dom, with the
server stood in for at `fetch`); `pnpm test:components` runs only those.

`pnpm test:coverage` runs the UI tests and shows how much of each `.ts` file in `ui/src` and `src-tauri/notice` they run.
Logic worth testing still goes in a `.ts` file of its own where it can (as `mailList.ts` and `calendarDates.ts` do for
the message list and the calendar): it is quicker to test there than through a rendered screen.

When you change how the core answers the UI, also run the conformance comparison, and for changes to windows, menus
or the tray, the window checks: both are in [docs/testing.md](docs/testing.md).

Every new or changed feature comes with tests, and every bug fix with a test that fails without it.

Pull requests go against `main` and are squash-merged.

CI builds the packages for macOS, Linux (x86-64 and ARM) and Windows from every pull request. A pull request that changes only
documentation (`docs/`, `.md` files, `CHANGELOG.md`) or `nix/source.json` skips the package, install and data-move
jobs, and the Nix job runs only when the Nix files change; the `CI passed` check sums up all the jobs.

## Changelog entries

Every change people can notice gets an entry under `## [Unreleased]` in `CHANGELOG.md`, in the pull request that
makes it. The format is [Keep a Changelog](https://keepachangelog.com/en/1.1.0/):

- Use only its headings: **Added**, **Changed**, **Deprecated**, **Removed**, **Fixed**, **Security**. How a change
  was tested belongs in the pull request, not the changelog.
- Write for the person using the app: what they see or can do now, not which file changed.
- A database migration gets one sentence saying so, and whether going back to the previous version still works.
  Don't add a line when nothing in the database changes.

The headings decide the next version ([docs/release-types.md](docs/release-types.md)): any **Added** entry or
migration makes it a minor release, only **Fixed** and **Security** a patch.

## Releasing

See [docs/releasing.md](docs/releasing.md): set the version with `node scripts/version.mjs <version>`, tag the commit
on `main`, approve the Release workflow, and publish the draft.

By contributing you agree that your contributions are licensed under the Apache License 2.0, like the rest of the
project.
