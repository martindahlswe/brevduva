# Releasing and updating

How a release is made, and how installed copies update themselves from it. Which number goes up is decided by
[release-types.md](release-types.md).

## Making a release

1. Set the version (`node scripts/version.mjs 1.6.1`) and give it a section in `CHANGELOG.md`. `pnpm version:check`
   checks both, and CI runs it on every pull request.
2. Tag the merged commit on `main` and push the tag (`git tag v1.6.1 && git push origin v1.6.1`). A tag on any other
   commit stops the run, and so does one on a commit whose CI run on `main` didn't pass: the Release workflow waits for
   that run first (`scripts/ci-green.mjs`), so a tag pushed right after the merge is fine.
3. The Release workflow (`.github/workflows/release.yml`) makes a **draft** GitHub release, then waits for your
   approval before it signs anything (see [the approval](#the-approval-before-signing-once-by-the-maintainer)). After
   that it builds and signs each system's packages, starts each system's release build on an empty data folder of its
   own (`src-tauri/checks/start-release.mjs`), joins `latest.json`, and checks that the release has all its files
   (below).
4. Publish the draft. Publishing is what installed copies see: they update to the latest **published** release
   (drafts and pre-releases are never offered).
5. Nix: `node scripts/nix-source.mjs v1.6.1` points `nix/source.json` at the new .deb (its SHA-256 as GitHub gives
   it). Commit that in its own pull request; `nix run github:martindahlswe/brevduva` then installs the release.

## What a release contains

The workflow fails unless the release has exactly these 13 files:

- macOS: `Brevduva-<v>-arm64-mac.zip`, `-mac.dmg`, `-mac.app.tar.gz` and its `.sig` (4)
- Windows: `Brevduva-<v>-x64-setup.exe` and its `.sig` (2)
- Linux: `Brevduva-<v>-amd64.deb` and `Brevduva-<v>-x86_64.rpm`, each with its `.sig` (4)
- Linux on 64-bit ARM: `Brevduva-<v>-arm64.deb` and its `.sig` (2)
- `latest.json` (1)

The names come from `src-tauri/stage.mjs`. Keep them: the `.zip` and the `-setup.exe` are the names Brevduva 0.11's
Electron updater looks for, so a 0.11 install can still update straight to the current version
([history](history/electron-to-tauri-updates.md)).

## How the app updates

The app uses Tauri's updater plugin (`src-tauri/src/updater.rs`). It reads `latest.json` from the newest published
release and downloads this system's package. It accepts the package only if it is signed with the release key for
exactly that version (`requireSignedVersion`). The package is installed when the user quits, or at once with
"Restart now".

- macOS: `…-mac.app.tar.gz` and its `.sig`.
- Windows: the `-setup.exe` and its `.sig`; the plugin runs it in passive mode. It is Tauri's NSIS installer, per user,
  into `%LOCALAPPDATA%\Brevduva` (hooks in `src-tauri/windows/hooks.nsh`).
- Linux: the .deb and the .rpm, each with a `.sig`, under the keys `linux-x86_64-deb` and `linux-x86_64-rpm`, and for
  64-bit ARM the .deb alone, `linux-aarch64-deb` (`src-tauri/linux-packages.mjs`). A .deb install is updated with the .deb and an .rpm install with the .rpm, through `pkexec`.
- Nix: a copy installed with Nix (`flake.nix`, `nix/package.nix`) doesn't update itself; Nix updates it.
- `latest.json` has one entry per system (`scripts/latest-json.mjs`). It must never have a bare `linux-<arch>` entry
  or a `linux-<arch>-appimage` one: an AppImage of 1.3.4 or earlier falls back to it and would write whatever it names
  (a .deb) over itself. The workflow fails if either is there. The last AppImage (1.3.4) only offers the .deb as a
  download; older ones find no entry for themselves, so their check fails quietly.

The "Check for Updates Automatically" setting is `autoUpdate` in `config.json`, and `lastVersion` decides when the
"updated" notice is shown.

## The release key (once, by the maintainer)

The key that signs the updates must stay private, and losing it means the installed apps can't take another update
without reinstalling. Make it on your own machine, with a password:

```bash
cargo tauri signer generate -w ~/.tauri/brevduva-updates.key
```

Then:

1. Copy the public half into the repository as `src-tauri/updater.pub` (the contents of
   `~/.tauri/brevduva-updates.key.pub`) and commit it. `stage.mjs` builds it into the app.
2. Give the release workflow the private key and its password as the secrets `TAURI_SIGNING_PRIVATE_KEY`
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

## Signing for macOS and Windows

The macOS app is signed ad hoc (not with a Developer ID, and not notarized), and the Windows installer isn't signed.
Paying for an Apple Developer ID and a Windows certificate was put off
([history/rust-tauri-plan.md](history/rust-tauri-plan.md#settled-questions)). The update signature above is separate
from this and always there.

## Building the release files yourself

On each system:

```bash
TAURI_SIGNING_PRIVATE_KEY_PATH=~/.tauri/brevduva-updates.key TAURI_SIGNING_PRIVATE_KEY_PASSWORD=… node src-tauri/stage.mjs --release
```

This writes this system's files (above) to `release/tauri/`, each signed, and `latest-<os>-<arch>.json` with this
system's entries for `latest.json`. `stage.mjs --target <triple>` builds for another system (cross-building), and the
notices it puts in the package are that system's. Join all systems' entries with
`node scripts/latest-json.mjs <folder> > latest.json` and attach everything to the release.

- Windows needs no more than Rust, Node and Tauri's command-line tool. Where `cargo install tauri-cli` can't build (no C
  compiler), the npm package does: `BREVDUVA_TAURI=<path to its tauri.cmd>`.
- Linux needs Tauri's usual packages, and `rpm` for the .rpm. `src-tauri/linux/run.sh release <version>` builds the
  .deb and .rpm in a container (on an ARM machine, the arm64 .deb).
- `--prebuilt` takes the web app in `resources/web` as it is (built once, on another machine).

The Release workflow does the same for a tag on macOS arm64, Windows x64, Linux x64 and Linux arm64 (Ubuntu 22.04, so the packages
link against libraries every supported system has).

## License notices in the packages

`stage.mjs` writes `THIRD-PARTY-NOTICES.txt` (`scripts/notices.mjs`) into every package, beside the web app, where
Help > Open-source licences shows it. Each system's lists what that system's build carries. The .deb and .rpm use the
system's own libraries, so they carry no third-party system libraries.

## Checking an update before a release

The whole update path can be tried on one machine without GitHub, with a throwaway key, on a copy of an installed app
and of a data folder. Build two versions, serve them, and start the older one pointed at the local `latest.json`.
`src-tauri/checks/updates/restart.js` expects to end on the version in its `NEXT` constant: set that to the newer
version first (the example uses 1.6.0 → 1.6.1). These steps are for macOS; the history page has the Linux container
and Windows variants.

```bash
S=/tmp/updates && mkdir -p $S
cargo tauri signer generate --ci -p test -w $S/test.key
echo '{"plugins":{"updater":{"dangerousInsecureTransportProtocol":true}}}' > $S/insecure.json
export BREVDUVA_UPDATER_PUBKEY="$(cat $S/test.key.pub)" TAURI_SIGNING_PRIVATE_KEY_PATH=$S/test.key TAURI_SIGNING_PRIVATE_KEY_PASSWORD=test
for v in 1.6.1 1.6.0; do node src-tauri/stage.mjs --release --version $v --bench --config $S/insecure.json && cp -R release/tauri $S/files-$v; done
node src-tauri/checks/updates/server.mjs $S 8765 1.6.0 1.6.1 &
# unpack files-1.6.0's .app.tar.gz into $S, then, on a copy of a data folder:
cp -cR <a copy of a data folder> $S/data
BREVDUVA_SPIKE_DATA=$S/data BREVDUVA_SPIKE_SCRIPT=src-tauri/checks/updates/restart.js \
  BREVDUVA_UPDATE_ENDPOINT=http://127.0.0.1:8765/latest.json BREVDUVA_UPDATE_DELAY=15 $S/Brevduva.app/Contents/MacOS/brevduva
```

`$S/data/logs/desktop.log` then shows the download and check of 1.6.1, `installed 1.6.1, restarting` and
`updated from 1.6.0 to 1.6.1`. `BREVDUVA_UPDATE_ENDPOINT` points any build at another `latest.json`, but the package
must still be signed with the key that build carries. On Windows, a GUI app's output goes nowhere unless it's
redirected (`Start-Process -RedirectStandardError`).

Checking the older step, from the Electron app 0.11 to the current version, is described in
[history/electron-to-tauri-updates.md](history/electron-to-tauri-updates.md).
