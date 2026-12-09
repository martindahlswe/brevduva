# Releasing the Tauri app (0.12 and later)

How Brevduva updates once it runs on Tauri, and what a release needs for that
([rust-tauri-plan.md](rust-tauri-plan.md), Phase 1, "Moving people over from Electron").

## Two updaters, one release

- **From 0.11 (Electron) to 0.12:** the Electron app's own updater (`src/update.ts`) does it, as for every earlier
  version. It takes the newest published GitHub release, downloads this system's file by name, checks it against the
  SHA-256 that GitHub reports, and swaps the app when the user quits. So the release carries files with the names it looks
  for, holding the Tauri app:
  - macOS: `Brevduva-<version>-<arch>-mac.zip`, holding `Brevduva.app`, with the same bundle ID as the Electron app.
- **From 0.12 on:** the Tauri app uses Tauri's updater plugin (`src-tauri/src/updater.rs`). It reads `latest.json` from
  the newest release and downloads this system's package. It accepts the package only if the package is signed with the
  release key for exactly that version (`requireSignedVersion`). The package is installed when the user quits, or now
  with "Restart now".
  - macOS: `Brevduva-<version>-<arch>-mac.app.tar.gz` and its `.sig`.
  - `latest.json`: one entry per system (`scripts/latest-json.mjs`).

The notice inside the window, the menu items and the "Check for Updates Automatically" setting work as under Electron,
and they keep the same setting in `config.json` (`autoUpdate`, `lastVersion`).

## The release key (once, by the maintainer)

The key that signs the updates must stay private, and losing it means the installed apps can't take another update
without reinstalling. Make it on your own machine, with a password:

```bash
cargo tauri signer generate -w ~/.tauri/brevduva-updates.key
```

Then:

1. Copy the public half into the repository as `src-tauri/updater.pub` (the contents of
   `~/.tauri/brevduva-updates.key.pub`) and commit it. `stage.mjs` builds it into the app.
2. Give the release workflow the private key and its password as the repository secrets `TAURI_SIGNING_PRIVATE_KEY`
   (the contents of the key file) and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.
3. Keep a copy of the key file and the password somewhere safe outside this machine (a password manager).

A build without `updater.pub` runs, but updates nothing ("this build has no update key").

## Building the release files (macOS so far)

```bash
TAURI_SIGNING_PRIVATE_KEY_PATH=~/.tauri/brevduva-updates.key TAURI_SIGNING_PRIVATE_KEY_PASSWORD=… node src-tauri/stage.mjs --release
```

This makes `target/release/bundle/macos/Brevduva.app` and, in `release/tauri/`, the zip for 0.11, the tar.gz and `.sig`
for the plugin, and `latest-darwin-<arch>.json`. Join the systems' entries with
`node scripts/latest-json.mjs release/tauri > latest.json` and attach everything to the release.

Still to do before 0.12 ships: the same for Windows (an NSIS installer that 0.11 can run, taking over the Electron
install) and Linux (AppImage, .deb), and the release workflow building all of it.

## Checking an update before a release

The whole path can be tried on this Mac without GitHub, with a throwaway key, on a copy of the installed app and of a data
folder. It was last run on 9 December 2026 (0.11.3 → 0.12.0 → 0.12.1), on a copy of a real data folder:

```bash
S=/tmp/updates && mkdir -p $S
cargo tauri signer generate --ci -p test -w $S/test.key
echo '{"plugins":{"updater":{"dangerousInsecureTransportProtocol":true}}}' > $S/insecure.json
export BREVDUVA_UPDATER_PUBKEY="$(cat $S/test.key.pub)" TAURI_SIGNING_PRIVATE_KEY_PATH=$S/test.key TAURI_SIGNING_PRIVATE_KEY_PASSWORD=test
for v in 0.12.1 0.12.0; do node src-tauri/stage.mjs --release --version $v --bench --config $S/insecure.json && cp -R release/tauri $S/files-$v; done
node src-tauri/checks/updates/server.mjs $S 8765 0.12.0 0.12.1 &
cp -cR /Applications/Brevduva.app $S/  # the installed Electron app, 0.11.x
node --experimental-strip-types src-tauri/checks/updates/old-updater.ts $S/Brevduva.app http://127.0.0.1:8765
# a moment later $S/Brevduva.app is the Tauri app, 0.12.0; now on a copy of a data folder:
cp -cR <a copy of a data folder> $S/data
BREVDUVA_SPIKE_DATA=$S/data BREVDUVA_SPIKE_SCRIPT=src-tauri/checks/updates/restart.js \
  BREVDUVA_UPDATE_ENDPOINT=http://127.0.0.1:8765/latest.json BREVDUVA_UPDATE_DELAY=15 $S/Brevduva.app/Contents/MacOS/brevduva
```

`$S/data/logs/desktop.log` then shows `updated from 0.11.3 to 0.12.0`, the download and check of 0.12.1, `installed
0.12.1, restarting` and `updated from 0.12.0 to 0.12.1`. `BREVDUVA_UPDATE_ENDPOINT` points any build at another
`latest.json`, but the package must still be signed with the key that build carries.
