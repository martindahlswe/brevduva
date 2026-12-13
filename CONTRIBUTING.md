# Contributing

Thanks for helping. Brevduva has three parts: the Rust shell (`src-tauri/`: windows, menus, notifications, updates,
packaging), the UI (`ui/`: mail, calendar, contacts, settings, themes) and the mail service, whose source is the
`ncmail` git submodule until the Rust core replaces it ([docs/rust-tauri-plan.md](docs/rust-tauri-plan.md)).

## Setting up

```bash
git clone --recurse-submodules https://github.com/martindahlswe/brevduva.git
cd brevduva
pnpm install
pnpm build
node src-tauri/stage.mjs                    # stage the resources
cargo run --manifest-path src-tauri/Cargo.toml   # a development build
```

Development builds keep their data in `Brevduva (development)`, apart from an installed Brevduva.

## Before opening a pull request

```bash
pnpm typecheck
pnpm test
cargo test --manifest-path src-tauri/Cargo.toml
pnpm test:ncmail  # the mail service's API tests (needs Docker), when the submodule changed
node src-tauri/stage.mjs --bundle   # when packaging changed
```

CI builds the packages for macOS, Linux and Windows from every pull request. A pull request that changes only
documentation (`docs/`, `.md` files, `CHANGELOG.md`) or `nix/source.json` skips the package, install and data-move
jobs, and the Nix job runs only when the Nix files change; the `CI passed` check sums up all the jobs. Pushes to main
run everything.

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
