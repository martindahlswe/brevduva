# Releasing and updating

How Brevduva updates itself, and what a release needs for that. The steps for tagging a release are in
[CONTRIBUTING.md](../CONTRIBUTING.md#releasing).

## Two updaters, one release

- **From 0.11 (Electron) to 0.12:** the Electron app's own updater (`src/update.ts`) does it, as for every earlier
  version. It takes the newest published GitHub release, downloads this system's file by name, checks it against the
  SHA-256 that GitHub reports, and swaps the app when the user quits. So the release carries files with the names it looks
  for, holding the Tauri app:
  - macOS: `Brevduva-<version>-<arch>-mac.zip`, holding `Brevduva.app`, with the same bundle ID as the Electron app.
  - Windows: `Brevduva-<version>-<arch>-setup.exe`, which 0.11 runs silently (`--updated /S`, and `--force-run` after
    "Restart now"). It's Tauri's NSIS installer, per user, into `%LOCALAPPDATA%\Brevduva`. Its hooks
    (`src-tauri/windows/hooks.nsh`) first run the Electron app's own uninstaller (from `%LOCALAPPDATA%\Programs\brevduva`,
    which keeps the data folder) and remove its folder and its entry in installed apps, and with `--force-run` start the
    new version afterwards.
  - Linux: `Brevduva-<version>-<arch>.AppImage` (x86_64 or arm64), which replaces the AppImage it runs from. The .deb
    (`Brevduva-<version>-<amd64|arm64>.deb`) is for people to install themselves, as before; from 1.1 so is the .rpm.
- **From 0.12 on:** the Tauri app uses Tauri's updater plugin (`src-tauri/src/updater.rs`). It reads `latest.json` from
  the newest release and downloads this system's package. It accepts the package only if the package is signed with the
  release key for exactly that version (`requireSignedVersion`). The package is installed when the user quits, or now
  with "Restart now".
  - macOS: `Brevduva-<version>-<arch>-mac.app.tar.gz` and its `.sig`.
  - Windows: the same `-setup.exe`, and its `.sig`; the plugin runs it in passive mode.
  - Linux: the same AppImage and .deb, and from 1.1 `Brevduva-<version>-<arch>.rpm` (Fedora), each with a `.sig`. An
    AppImage replaces itself; a .deb install is updated with the .deb and an .rpm install with the .rpm, through
    `pkexec`. A copy installed with Nix (`flake.nix`, `nix/package.nix`) doesn't update itself.
  - The AppImage is being retired: in the last release that has one, the Tauri app run as an AppImage installs
    nothing. It looks at the .deb's entry only for the version, offers it as a download, and says once in the window
    that it should be swapped for the .deb or .rpm (`updater.rs`, the "appimage" notice). The release after it drops
    the AppImage. `latest.json` must then have no bare `linux-x86_64` entry: an older AppImage falls back to it and
    would write whatever it names (a .deb) over itself.
  - Nix: after publishing, `node scripts/nix-source.mjs vX.Y.Z` points `nix/source.json` at the new .deb (its
    SHA-256 as GitHub gives it); commit it, and `nix run github:martindahlswe/brevduva` installs that release.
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

## The approval before signing (once, by the maintainer)

The Release workflow's packaging jobs, the only ones given the release key, run in a GitHub environment named
`release`. Until it has protection rules, GitHub creates it on the first run and lets the jobs through. To make every
release wait for your approval before anything is signed:

1. On GitHub, open the repository's **Settings**, then **Environments** in the left column.
2. Click **release** if it is listed (after the first release run), otherwise **New environment**, type `release` and
   click **Configure environment**.
3. Tick **Required reviewers**, type your GitHub user name in the box and pick yourself. Leave **Prevent self-review**
   unticked: you push the tag and approve it.
4. Under **Deployment branches and tags**, choose **Selected branches and tags**, click **Add deployment branch or tag
   rule**, choose **Tag**, type `v*` and click **Add rule**.
5. Click **Save protection rules**.

From then on a release run stops after "Draft release" with "Waiting for review". Open the run (Actions, Release),
click **Review deployments**, tick **release** and click **Approve and deploy**: that one approval lets the three
systems' jobs go on. **Reject** ends the run with nothing signed; delete the draft release and the tag.

Optionally, move the two secrets from the repository to the environment (on the same page, **Environment secrets**,
**Add environment secret**, with the same names and values), then delete the repository ones under **Secrets and
variables**, **Actions**: only an approved job can read them then.

## Building the release files

On each system:

```bash
TAURI_SIGNING_PRIVATE_KEY_PATH=~/.tauri/brevduva-updates.key TAURI_SIGNING_PRIVATE_KEY_PASSWORD=… node src-tauri/stage.mjs --release
```

This writes this system's files (above) to `release/tauri/`, each signed, and `latest-<os>-<arch>.json` with this
system's entries for `latest.json`. `stage.mjs --target <triple>` builds for another system (cross-building), and
the notices it puts in the package are that system's. Join all systems' entries with `node scripts/latest-json.mjs <folder> > latest.json`
and attach everything to the release.

- Windows needs no more than Rust, Node and Tauri's command-line tool. Where `cargo install tauri-cli` can't build (no C
  compiler), the npm package does: `BREVDUVA_TAURI=<path to its tauri.cmd>`.
- Linux needs Tauri's usual packages plus `file` (the AppImage tool uses it).
- `--prebuilt` takes the web app in `resources/web` as it is (built once, on another machine).

The Release workflow (`.github/workflows/release.yml`) does all of this for a tag: each system's job (after your
approval, above) runs `stage.mjs --release` on macOS arm64, Windows x64 and Linux x64 (Ubuntu 22.04, so the AppImage
runs on systems that old), with the key from the secrets, and uploads the files to the draft release. A last job joins
the `latest-*.json` into `latest.json`, checks it has all three systems, replaces them with it, and checks that the
release has these 14 files:

- macOS: `Brevduva-<v>-arm64-mac.zip`, `-mac.dmg`, `-mac.app.tar.gz` and its `.sig` (4)
- Windows: `Brevduva-<v>-x64-setup.exe` and its `.sig` (2)
- Linux: `Brevduva-<v>-x86_64.AppImage`, `Brevduva-<v>-amd64.deb`, `Brevduva-<v>-x86_64.rpm`, each with its `.sig` (6),
  and `Brevduva-<v>-appimage-packages.txt` (1)
- `latest.json` (1)

## License notices in the packages

`stage.mjs` writes `THIRD-PARTY-NOTICES.txt` (`scripts/notices.mjs`) into every package, beside the web app, where
Help > Open-source licences shows it. Each system's lists what that system's build carries. On Linux the AppImage has
its own: the same, plus the system libraries it carries from Ubuntu 22.04 (linuxdeploy copies them in), their license
texts and the written offer of their source. The .deb and .rpm, which use the system's libraries, don't have that part.

- The Ubuntu packages whose copyright file the AppImage doesn't carry are listed by hand in
  `scripts/notices/appimage.json` (with their license text in `scripts/notices/` where it must be passed on). CI
  (`scripts/notices-appimage.mjs`, in the Linux package job) traces each library in the built AppImage to its Ubuntu
  package and fails if one has neither its copyright file in the AppImage nor an entry there.
- The release attaches `Brevduva-<v>-appimage-packages.txt`: the exact Ubuntu packages and versions the AppImage's
  libraries come from, and their source packages. Keep it with the release: it is what the source offer refers to.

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

On Linux the same runs in the container: `src-tauri/linux/run.sh release 0.12.1 --bench --config
/work/updates/insecure.json`, the same for 0.12.0, then `src-tauri/linux/run.sh update`. That one has 0.11's updater
replace an AppImage with 0.12.0, which then updates itself to 0.12.1 and restarts. It was last run on 9 December 2026.

On Windows, build the two versions the same way, run `old-updater.ts` on an installed 0.11 (`...\Programs\brevduva\Brevduva.exe`),
and then start the new `%LOCALAPPDATA%\Brevduva\brevduva.exe` with the variables above. A Windows app's output goes
nowhere unless it's redirected (`Start-Process -RedirectStandardError`). Last run on 10 December 2026, on Windows 11 on Arm, from an installed
0.11.3 (x64) with IMAP and Nextcloud accounts: the Electron app was removed with its data kept, 0.12.0 read its key
(DPAPI), and 0.12.0 updated itself to 0.12.1.
