// Brevduva 0.11's own updater, from the Electron app (src/update.ts until 1.6). The Tauri app doesn't run it
// (src-tauri/src/updater.rs does the job): it is kept for state.ts and for checking that a 0.11 install still updates
// (src-tauri/checks/updates/old-updater.ts, src-tauri/notice/test/update.test.ts). The comment below describes it as it was.
// Updates from the latest published GitHub release. Electron's own updater (Squirrel) needs a code-signed app on macOS,
// which Brevduva is not yet, so this is a small one of its own:
//   1. ask GitHub for the latest release (published ones only: drafts and pre-releases are skipped);
//   2. when it is newer, download this system's package and check its SHA-256 against the digest GitHub reports for it;
//   3. install it when the app quits: on macOS the app bundle is swapped for the new one, on Windows the installer runs
//      silently, a Linux AppImage replaces itself. A .deb (or any install the app cannot write to) only offers the download.
// Nothing here uses Electron, so it can be tested on its own (src-tauri/notice/test/update.test.ts); src/main.ts wires it to the app.
import { spawn, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { accessSync, chmodSync, constants, createWriteStream, mkdtempSync, renameSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";

export const REPO = "martindahlswe/brevduva";

export interface Asset { name: string; size: number; browser_download_url: string; digest?: string | null }
export interface Release { tag_name: string; name?: string; html_url: string; draft?: boolean; prerelease?: boolean; body?: string; assets: Asset[] }

/** How this copy of the app was installed, which decides how it can be updated. */
export type Install =
  | { kind: "mac"; app: string }          // an .app bundle: swapped for the new one
  | { kind: "windows" }                   // NSIS installer, per user
  | { kind: "appimage"; file: string }    // the AppImage file itself
  | { kind: "manual"; why: string };      // .deb, a read-only location, a development build: download it yourself

/** "v1.2.3" → [1, 2, 3]; null for anything else (pre-release versions are never offered). */
export function parseVersion(v: string): [number, number, number] | null {
  const m = /^v?(\d+)\.(\d+)\.(\d+)$/.exec(v.trim());
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
}

export function isNewer(candidate: string, current: string): boolean {
  const a = parseVersion(candidate), b = parseVersion(current);
  if (!a || !b) return false;
  for (let i = 0; i < 3; i++) if (a[i] !== b[i]) return a[i]! > b[i]!;
  return false;
}

/** The package this install needs from a release, by the names electron-builder.config.cjs gives them. */
export function pickAsset(release: Release, install: Install, arch: string): Asset | null {
  const v = release.tag_name.replace(/^v/, "");
  const want = install.kind === "mac" ? [`Brevduva-${v}-${arch}-mac.zip`]
    : install.kind === "windows" ? [`Brevduva-${v}-${arch}-setup.exe`]
    : install.kind === "appimage" ? [`Brevduva-${v}-${arch}.AppImage`, ...(arch === "x64" ? [`Brevduva-${v}-x86_64.AppImage`] : [])]
    : [];
  return release.assets.find((a) => want.includes(a.name)) ?? null;
}

/** The SHA-256 GitHub reports for an asset ("sha256:…"), as hex; null when it reports none. */
export function sha256Of(asset: Asset): string | null {
  const m = /^sha256:([0-9a-f]{64})$/i.exec(asset.digest ?? "");
  return m ? m[1]!.toLowerCase() : null;
}

/** Where the app runs from, and whether it can replace itself there. */
export function detectInstall(o: { platform: string; execPath: string; packaged: boolean; appImage?: string }): Install {
  if (!o.packaged) return { kind: "manual", why: "development build" };
  if (o.platform === "darwin") {
    const app = dirname(dirname(dirname(o.execPath))); // …/Brevduva.app/Contents/MacOS/Brevduva
    if (!app.endsWith(".app")) return { kind: "manual", why: "not an app bundle" };
    // started from the disk image or the Downloads folder without being moved: macOS runs a read-only copy
    if (app.includes("/AppTranslocation/") || app.startsWith("/Volumes/")) return { kind: "manual", why: "move Brevduva to the Applications folder to get updates" };
    if (!writable(dirname(app))) return { kind: "manual", why: `cannot write to ${dirname(app)}` };
    return { kind: "mac", app };
  }
  if (o.platform === "win32") return { kind: "windows" };
  if (o.platform === "linux" && o.appImage) return writable(dirname(o.appImage)) ? { kind: "appimage", file: o.appImage } : { kind: "manual", why: `cannot write to ${dirname(o.appImage)}` };
  return { kind: "manual", why: "installed by the system's package manager" };
}

function writable(dir: string): boolean {
  try { accessSync(dir, constants.W_OK); return true; } catch { return false; }
}

export interface CheckResult { release: Release; version: string; newer: boolean; asset: Asset | null }

/** Asks GitHub for the latest release. `api` is overridden by tests (BREVDUVA_UPDATE_API in development builds). */
export async function checkLatest(o: { current: string; install: Install; arch: string; api?: string; fetchImpl?: typeof fetch }): Promise<CheckResult> {
  const f = o.fetchImpl ?? fetch;
  const r = await f(`${o.api ?? "https://api.github.com"}/repos/${REPO}/releases/latest`, {
    headers: { accept: "application/vnd.github+json", "user-agent": `Brevduva/${o.current}`, "x-github-api-version": "2022-11-28" },
    signal: AbortSignal.timeout(20_000),
  });
  if (r.status === 404) throw new Error("No release has been published yet.");
  if (!r.ok) throw new Error(`GitHub answered ${r.status} when asked for the latest release.`);
  const release = (await r.json()) as Release;
  if (release.draft || release.prerelease) throw new Error("GitHub offered a draft or pre-release as the latest release.");
  const version = release.tag_name.replace(/^v/, "");
  const newer = isNewer(version, o.current);
  return { release, version, newer, asset: newer ? pickAsset(release, o.install, o.arch) : null };
}

/** Downloads the asset into a new temporary folder and checks it against GitHub's digest. Returns the file. */
export async function download(asset: Asset, o: { fetchImpl?: typeof fetch; onProgress?: (done: number, total: number) => void } = {}): Promise<string> {
  const expected = sha256Of(asset);
  if (!expected) throw new Error(`GitHub reports no checksum for ${asset.name}, so it is not installed.`);
  if (!/^[\w.-]+$/.test(asset.name)) throw new Error(`Unexpected file name ${asset.name}.`);
  const r = await (o.fetchImpl ?? fetch)(asset.browser_download_url, { redirect: "follow", signal: AbortSignal.timeout(30 * 60_000) });
  if (!r.ok || !r.body) throw new Error(`The download of ${asset.name} failed (${r.status}).`);
  const dir = mkdtempSync(join(tmpdir(), "brevduva-update-"));
  const file = join(dir, asset.name);
  const hash = createHash("sha256");
  let done = 0;
  const body = Readable.fromWeb(r.body as any);
  body.on("data", (chunk: Buffer) => { hash.update(chunk); done += chunk.length; o.onProgress?.(done, asset.size); });
  try {
    await pipeline(body, createWriteStream(file, { mode: 0o600 }));
    const got = hash.digest("hex");
    if (got !== expected) throw new Error(`${asset.name} does not match its checksum (got ${got.slice(0, 12)}…, expected ${expected.slice(0, 12)}…), so it is not installed.`);
    if (statSync(file).size !== asset.size) throw new Error(`${asset.name} has the wrong size.`);
    return file;
  } catch (e) { rmSync(dir, { recursive: true, force: true }); throw e; }
}

/** macOS: unpacks the downloaded zip next to nothing important and checks it is the version that was asked for. */
export function unpackMac(zip: string, version: string): string {
  const out = join(dirname(zip), "unpacked");
  execFileSync("/usr/bin/ditto", ["-x", "-k", zip, out]);
  const app = join(out, "Brevduva.app");
  const got = execFileSync("/usr/bin/plutil", ["-extract", "CFBundleShortVersionString", "raw", join(app, "Contents", "Info.plist")], { encoding: "utf8" }).trim();
  if (got !== version) throw new Error(`The downloaded app is version ${got}, not ${version}.`);
  return app;
}

/**
 * The shell script that swaps the app bundle once this process has exited, and starts the new one when asked. When the
 * swap fails halfway, the old app is put back.
 */
export function macSwapScript(): string {
  return [
    'while kill -0 "$BD_PID" 2>/dev/null; do sleep 0.2; done',
    'rm -rf "$BD_OLD"',
    'if mv "$BD_APP" "$BD_OLD"; then',
    '  if mv "$BD_NEW" "$BD_APP"; then rm -rf "$BD_OLD"; else mv "$BD_OLD" "$BD_APP"; fi',
    "fi",
    'rm -rf "$BD_TMP"',
    'if [ "$BD_RELAUNCH" = 1 ]; then open "$BD_APP"; fi',
  ].join("\n");
}

/**
 * Starts installing a downloaded package; the caller then quits the app. With `relaunch` the new version starts when
 * done (on Linux the caller relaunches through Electron, see main.ts).
 */
export function install(inst: Install, file: string, version: string, relaunch: boolean) {
  if (inst.kind === "mac") {
    const app = unpackMac(file, version);
    const env = { ...process.env, BD_PID: String(process.pid), BD_APP: inst.app, BD_NEW: app, BD_OLD: `${inst.app}.old`, BD_TMP: dirname(file), BD_RELAUNCH: relaunch ? "1" : "0" };
    spawn("/bin/sh", ["-c", macSwapScript()], { env, detached: true, stdio: "ignore" }).unref();
  } else if (inst.kind === "windows") {
    // electron-builder's NSIS installer: /S installs silently over the running copy once it has quit, --force-run starts it
    spawn(file, ["--updated", "/S", ...(relaunch ? ["--force-run"] : [])], { detached: true, stdio: "ignore" }).unref();
  } else if (inst.kind === "appimage") {
    const next = join(dirname(inst.file), `.${basename(inst.file)}.update`);
    renameOrCopy(file, next);
    chmodSync(next, 0o755);
    renameSync(next, inst.file); // a running AppImage can be replaced: it keeps running from the old file
  } else {
    throw new Error(`This copy of Brevduva cannot update itself (${inst.why}).`);
  }
}

function renameOrCopy(from: string, to: string) {
  try { renameSync(from, to); } catch { execFileSync("cp", [from, to]); rmSync(from, { force: true }); }
}
