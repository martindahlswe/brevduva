// Release: the app just built for release (the LTO binary that ships, not CI's ci-profile build) starts on an empty
// data folder of its own, is still running after 20 seconds and has made its database. BREVDUVA_SPIKE_DATA gives it
// that folder, and with it no keychain entry and no single-instance lock, so it never touches an installed
// Brevduva's data on the machine. Linux needs a display:
//   xvfb-run -a dbus-run-session -- node src-tauri/checks/start-release.mjs [binary]
// The binary: the macOS app bundle's, else target/release/brevduva (CARGO_TARGET_DIR honoured).
import { spawn, execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { appBinary, buildDir } from "./build-dir.mjs";

/** Whether a file of that name is anywhere under dir. */
export function findFile(dir, name) {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isFile() && e.name === name) return true;
    if (e.isDirectory() && findFile(p, name)) return true;
  }
  return false;
}

/**
 * Starts command on an empty data folder and checks it after `seconds`: still running, with `dbFile` made in its
 * folder. Stops it either way. { ok, reason, output }.
 */
export async function startCheck({ command, args = [], seconds = 20, dbFile = "brevduva.sqlite", env = process.env }) {
  const data = mkdtempSync(join(tmpdir(), "brevduva-release-start-"));
  const child = spawn(command, args, { env: { ...env, BREVDUVA_SPIKE_DATA: data }, stdio: ["ignore", "pipe", "pipe"] });
  let output = "";
  child.stdout.on("data", (b) => { output += b; });
  child.stderr.on("data", (b) => { output += b; });
  let exited = null;
  const gone = new Promise((resolve) => child.on("exit", (code, signal) => { exited = signal ?? code; resolve(); }));
  child.on("error", (e) => { output += String(e); });
  await Promise.race([gone, new Promise((r) => setTimeout(r, seconds * 1000))]);
  const running = exited === null;
  const made = findFile(data, dbFile);
  if (running) {
    if (process.platform === "win32") { try { execFileSync("taskkill", ["/pid", String(child.pid), "/t", "/f"], { stdio: "ignore" }); } catch { /* gone */ } }
    else child.kill();
    await Promise.race([gone, new Promise((r) => setTimeout(r, 5000))]);
  }
  try { rmSync(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 1000 }); } catch { /* left for the runner */ }
  if (!running) return { ok: false, reason: `it ended after less than ${seconds} s (${exited})`, output };
  if (!made) return { ok: false, reason: `no ${dbFile} in its data folder after ${seconds} s`, output };
  return { ok: true, reason: `still running after ${seconds} s, with its database made`, output };
}

/** The binary that ships: inside the macOS app bundle, else the release build's. */
export function releaseBinary({ root, env = process.env, platform = process.platform }) {
  if (platform === "darwin") {
    const macos = join(buildDir({ root, profile: "release", env }), "bundle", "macos");
    const app = existsSync(macos) ? readdirSync(macos).find((n) => n.endsWith(".app")) : undefined;
    if (app) {
      const bin = join(macos, app, "Contents", "MacOS");
      const exe = readdirSync(bin).find((n) => statSync(join(bin, n)).isFile());
      if (exe) return join(bin, exe);
    }
  }
  return appBinary({ root, profile: "release", env, platform });
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
  const exe = process.argv[2] ?? releaseBinary({ root });
  console.log(`starting ${exe}`);
  const r = await startCheck({ command: exe });
  console.log(`the release build: ${r.reason}`);
  if (!r.ok) { console.log(r.output.split("\n").slice(-60).join("\n")); process.exit(1); }
}
