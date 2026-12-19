# History: updating from the Electron app (0.11) to Tauri

Brevduva 0.11 and earlier were Electron apps with an updater of their own. Release 0.12 moved to Tauri
([rust-tauri-plan.md](rust-tauri-plan.md)), and every release since still has to be something a 0.11 install can update
to. This page keeps how that works and how it was checked. The current release steps are in
[../releasing.md](../releasing.md).

## Two updaters, one release

- **From 0.11 (Electron):** the Electron app's own updater (`src/update.ts` in 0.11's source) takes the newest
  published GitHub release, downloads this system's file by name, checks it against the SHA-256 that GitHub reports,
  and swaps the app when the user quits. So every release still carries files with the names it looks for, holding the
  Tauri app:
  - macOS: `Brevduva-<version>-<arch>-mac.zip`, holding `Brevduva.app`, with the same bundle ID as the Electron app.
  - Windows: `Brevduva-<version>-<arch>-setup.exe`, which 0.11 runs silently (`--updated /S`, and `--force-run` after
    "Restart now"). Its hooks (`src-tauri/windows/hooks.nsh`) first run the Electron app's own uninstaller (from
    `%LOCALAPPDATA%\Programs\brevduva`, which keeps the data folder), remove its folder and its entry in installed
    apps, and with `--force-run` start the new version afterwards.
  - Linux: 0.11's AppImage was replaced by the 0.12 AppImage. Releases after 1.3.4 have no AppImage, so a 0.11
    AppImage no longer finds an update; the .deb and .rpm are installed by hand.
- **From 0.12 on:** Tauri's updater plugin, as described in [../releasing.md](../releasing.md#how-the-app-updates).

The notice inside the window, the menu items and the "Check for Updates Automatically" setting work as they did under
Electron, and they keep the same settings in `config.json` (`autoUpdate`, `lastVersion`).

## Signing under Electron

The Electron app could be signed with a Developer ID and notarized, from repository secrets (`MAC_CERTIFICATE`,
`MAC_CERTIFICATE_PASSWORD`, `APPLE_API_KEY_P8`, `APPLE_API_KEY_ID`, `APPLE_API_ISSUER`). The Tauri release workflow
doesn't use them: the Tauri app is signed ad hoc.

## Checking the update from 0.11

Last run on 9 December 2026 (0.11.3 → 0.12.0 → 0.12.1), on a copy of a real data folder. As in
[../releasing.md](../releasing.md#checking-an-update-before-a-release), but the first step is the Electron app's own
updater, run outside the app by `src-tauri/checks/updates/old-updater.ts`:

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

`$S/data/logs/desktop.log` then showed `updated from 0.11.3 to 0.12.0`, the download and check of 0.12.1,
`installed 0.12.1, restarting` and `updated from 0.12.0 to 0.12.1`.

On Linux the container's `update` check (`src-tauri/linux/run.sh`) had 0.11's updater replace an AppImage with
0.12.0, which then updated itself to 0.12.1 (9 December 2026).

On Windows: build the two versions the same way, run `old-updater.ts` on an installed 0.11
(`...\Programs\brevduva\Brevduva.exe`), then start the new `%LOCALAPPDATA%\Brevduva\brevduva.exe` with the variables
above. Last run on 10 December 2026, on Windows 11 on Arm, from an installed 0.11.3 (x64) with IMAP and Nextcloud
accounts: the Electron app was removed with its data kept, 0.12.0 read its key (DPAPI), and 0.12.0 updated itself to
0.12.1.

## The AppImage (until 1.3.4)

Until 1.3.4 Linux releases had an AppImage, which carried Ubuntu's libraries with their own notices and a list of their
packages attached to each release; those releases keep theirs. The last AppImage (1.3.4) installs nothing: it reads the
.deb's entry only for the version, offers it as a download, and said once in the window to switch to the .deb or .rpm.
