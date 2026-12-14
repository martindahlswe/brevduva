# Contributing

Thanks for helping.

## How the code is laid out

Brevduva is a [Tauri](https://tauri.app) app: a Rust shell around a React UI in the system's web view. Mail,
calendars and contacts are handled by a Rust core on SQLite, which runs inside the app.

| Folder | What it is |
| --- | --- |
| `ui/` | the React UI: mail, calendar, contacts, tasks, settings, themes. `ui/src/embed.ts` is its bridge to the shell |
| `src-tauri/` | the shell: windows, menus, tray, notifications, keychain, updater (`src/updater.rs`), packaging (`stage.mjs`) |
| `core/` | `brevduva-core`: IMAP, SMTP, CalDAV, CardDAV, Sieve, OpenPGP, S/MIME, Nextcloud, the local model, the SQLite store. It knows nothing about HTTP, Tauri or the UI (`scripts/check-core.sh` checks this) |
| `adapters/http/` | the routes and JSON the UI uses, on axum. Also run on its own as `brevduva-service` for tests |
| `adapters/tauri/` | answers the page's requests in-process, over the app's own URI scheme: no port, no token |
| `migrate/` | the one-time move of a 0.x data folder (PostgreSQL, Electron's keychain key) into SQLite |

Left over from 0.x, and still built for the tests that compare the Rust core with it: the `ncmail/` submodule (the
old Node mail service and its test servers), `scripts/build.mjs` (which bundles that service), `src/` (the Electron
shell) and `src-tauri/legacy/`. PostgreSQL is bundled only for the data move; it leaves in 1.3. Don't change anything
inside `ncmail/`.

## Setting up

You need Node.js 22 or later, pnpm, git and Rust, plus what [Tauri needs on your
system](https://tauri.app/start/prerequisites/).

```bash
git clone --recurse-submodules https://github.com/martindahlswe/brevduva.git
cd brevduva
pnpm install
pnpm build                # the UI, and the old service the comparison tests use
node src-tauri/stage.mjs  # the app's resources: the UI build and PostgreSQL
cargo run                 # a development build
```

A development (debug) build keeps its data in `Brevduva (development)`, next to the installed app's folder. A test
app made with `node src-tauri/stage.mjs --bundle` uses `Brevduva Test`. Neither touches an installed Brevduva's data.

## Before opening a pull request

```bash
pnpm version:check
pnpm typecheck
pnpm test
cargo test -p brevduva -p brevduva-store -p brevduva-core -p brevduva-http -p brevduva-mail -p brevduva-nextcloud
bash scripts/check-core.sh
node src-tauri/stage.mjs --bundle   # when packaging changed
```

When you change how the core answers the UI, also run the comparison with the old service. It needs Docker for the
test servers:

```bash
pnpm --dir ncmail test:up
cargo build -p brevduva-http -p brevduva
node adapters/http/conformance/compare.mjs
```

Pull requests go against `main` and are squash-merged.

CI builds the packages for macOS, Linux and Windows from every pull request. A pull request that changes only
documentation (`docs/`, `.md` files, `CHANGELOG.md`) or `nix/source.json` skips the package, install and data-move
jobs, and the Nix job runs only when the Nix files change; the `CI passed` check sums up all the jobs. A merge to main
is checked the same way.

## Releasing

1. Set the version (`node scripts/version.mjs 0.6.3`) and add a section to `CHANGELOG.md`; `pnpm version:check`
   checks both.
2. Tag the commit on main (`git tag v0.6.3 && git push origin v0.6.3`). The Release workflow builds the packages for
   each system and attaches them to a draft GitHub release, with `latest.json`, which a maintainer then publishes.
3. Publishing it is what installed copies see: they update to the latest published release (drafts and pre-releases
   are never offered). From 0.12 the packages are the Tauri app's, signed with the release key (the
   `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` secrets). Keep the names `src-tauri/stage.mjs`
   gives them, as 0.11's updater looks for those. See [docs/releasing-tauri.md](docs/releasing-tauri.md).

### Signing and notarizing the macOS app

This is how the Electron app (0.11 and before) was signed. The Tauri app isn't signed with a Developer ID yet: the
Release workflow signs it ad hoc whatever the secrets.

Without these repository secrets the Release workflow signs the macOS app ad hoc, and macOS warns the first time it is
opened. With them it signs the app with a Developer ID under the hardened runtime and has Apple notarize it, then
checks the result (`codesign`, `stapler validate`, `spctl`). All of it needs a paid Apple Developer Program membership.

| Secret | What it is |
| --- | --- |
| `MAC_CERTIFICATE` | the "Developer ID Application" certificate with its private key, exported from Keychain Access as .p12, in base64 (`base64 -i cert.p12`) |
| `MAC_CERTIFICATE_PASSWORD` | the password chosen when exporting the .p12 |
| `APPLE_API_KEY_P8` | the contents of an App Store Connect API key (.p8, with the Developer role) |
| `APPLE_API_KEY_ID` | that key's ID |
| `APPLE_API_ISSUER` | the issuer ID shown above the keys in App Store Connect (Users and Access > Integrations) |

Add them with `gh secret set <name> --repo martindahlswe/brevduva`. Locally, `BREVDUVA_MAC_SIGN=1` with `CSC_LINK`,
`CSC_KEY_PASSWORD`, `APPLE_API_KEY` (the .p8 file's path), `APPLE_API_KEY_ID` and `APPLE_API_ISSUER` does the same.

By contributing you agree that your contributions are licensed under the Apache License 2.0, like the rest of the
project.
