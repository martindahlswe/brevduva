// CI: the in-app checks that were run by hand (navigate.js, own-windows.js, upload-download.js), each in the app (a bench
// build, as smoke.mjs) on a fresh copy of a seeded data folder this makes first, as linux/inside.sh seed does: a key
// (seed-folder.mjs), a start that makes the database, an account on a closed port, and a start that fills its Inbox
// (BREVDUVA_BENCH_SEED). Fails when a check does. From the repository, after a bench build:
//   node src-tauri/checks/app-checks.mjs [check.js ...]
//   Linux: xvfb-run -a dbus-run-session -- node src-tauri/checks/app-checks.mjs
// BREVDUVA_EXE: another build; APP_CHECKS_SEED: how many messages to seed (2,000).
import { spawn, execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { appBinary } from "./build-dir.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..");
const exe = process.env.BREVDUVA_EXE ?? appBinary({ root });
const seed = Number(process.env.APP_CHECKS_SEED ?? 2000);
const NAME = "Brevduva (development)";
const dir = mkdtempSync(join(tmpdir(), "brevduva-app-checks-"));
const seeded = join(dir, "seeded", NAME);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** Ends the app and what it started (the webview's processes). */
function stop(child) {
  return new Promise((r) => {
    if (child.exitCode !== null || child.signalCode !== null) return r();
    child.once("exit", () => r());
    if (process.platform === "win32") {
      try { execFileSync("taskkill", ["/T", "/F", "/PID", String(child.pid)], { stdio: "ignore" }); } catch { /* gone */ }
      return setTimeout(r, 3000);
    }
    try { process.kill(-child.pid, "SIGTERM"); } catch { child.kill("SIGTERM"); }
    setTimeout(() => { try { process.kill(-child.pid, "SIGKILL"); } catch { /* gone */ } r(); }, 10_000);
  });
}

/**
 * The app on `data` with `script` (in checks/, or JavaScript before it: `prelude`), until a line of the page matches
 * `until` or the app quits, at most `limit` ms (`quits`: the script then quits the app itself, given a moment). The
 * page's lines ([test main] …), the whole output, and whether the app quit by itself.
 */
async function run(data, { script = "started.js", prelude = "", env = {}, until = /^done/, limit = 240_000, quits = false } = {}) {
  const file = join(dir, `${script.replace(/\W/g, "-")}-${Date.now()}.js`);
  writeFileSync(file, `${prelude}\n${readFileSync(join(here, script), "utf8")}`);
  // Linux keeps the webview's storage (the last view and folder, what it cached) under XDG_DATA_HOME, not in the data
  // folder: one of its own per folder, so a check starts as on a new computer, whatever the one before it left showing
  const web = join(dirname(data), "webview");
  const own = process.platform === "linux" ? { XDG_DATA_HOME: join(web, "data"), XDG_CACHE_HOME: join(web, "cache") } : {};
  const child = spawn(exe, [], {
    detached: process.platform !== "win32",
    stdio: ["ignore", "pipe", "pipe"],
    env: { ...process.env, ...own, NO_AT_BRIDGE: "1", BREVDUVA_SPIKE_DATA: data, BREVDUVA_SPIKE_SCRIPT: file, BREVDUVA_BENCH_SEED: String(seed), ...env },
  });
  let out = "";
  const lines = [];
  let quit = false;
  const done = new Promise((resolve) => {
    let buf = "";
    const take = (b) => {
      out += b;
      buf += b;
      for (let n; (n = buf.indexOf("\n")) >= 0;) {
        const l = buf.slice(0, n);
        buf = buf.slice(n + 1);
        const m = l.match(/^\[test main\] (.*)$/);
        if (m) {
          lines.push(m[1]);
          if (until.test(m[1])) resolve();
        }
      }
    };
    child.stdout.on("data", take);
    child.stderr.on("data", take);
    child.on("exit", () => { quit = true; resolve(); });
    setTimeout(resolve, limit).unref();
  });
  await done;
  // a moment for the app to quit by itself, when the script asked it to
  for (let i = 0; i < 40 && !quit && quits; i++) await sleep(250);
  const byItself = quit;
  await stop(child);
  return { lines, out, quit: byItself };
}

// ---- the seeded folder ----

console.log(`seeding a data folder with ${seed} messages in ${dirname(seeded)}`);
execFileSync(process.execPath, [join(here, "seed-folder.mjs"), "key", seeded], { stdio: "inherit" });
const first = await run(seeded, { prelude: "window.__smokeQuit = true;", quits: true, limit: 180_000 });
if (!existsSync(join(seeded, "brevduva.sqlite"))) {
  console.log("the app did not make its database:");
  console.log(first.out.split("\n").slice(-60).join("\n"));
  process.exit(1);
}
execFileSync(process.execPath, [join(here, "seed-folder.mjs"), "account", seeded], { stdio: "inherit" });
const second = await run(seeded, { prelude: "window.__smokeQuit = true;", quits: true, limit: 300_000 });
const filled = second.out.match(/bench: (.*)/)?.[1] ?? "no word about the Inbox";
console.log(`seed: ${filled}`);
if (!/^filled the Inbox/.test(filled)) {
  console.log(second.out.split("\n").slice(-60).join("\n"));
  process.exit(1);
}

// ---- the checks ----

const checks = {
  /** What the shell asks the page to do, checked in the page. */
  "navigate.js": async (data) => {
    const r = await run(data, { script: "navigate.js", prelude: `window.__newsletterId = "${seed + 1}";`, until: /^(done|failed)/ });
    return { ...r, ok: r.lines.includes("done") && !r.lines.some((l) => l.startsWith("failed")) };
  },
  /** The composer and Settings in windows of their own. */
  "own-windows.js": async (data) => {
    const r = await run(data, { script: "own-windows.js", until: /^done:/ });
    return { ...r, ok: r.lines.includes("done: all passed") };
  },
  /** A file up and down again through the app's own scheme (as scheme-files.mjs, on the seeded folder). */
  "upload-download.js": async (data) => {
    const downloads = join(dirname(data), "downloads");
    mkdirSync(downloads, { recursive: true });
    const r = await run(data, { script: "upload-download.js", env: { BREVDUVA_SPIKE_DOWNLOADS: downloads }, until: /^done/, limit: 180_000, quits: true });
    const file = join(downloads, "scheme-check.bin");
    const expected = Buffer.from(new Uint8Array(2 * 1024 * 1024).map((_, i) => (i * 7) % 251));
    const found = [
      ["an upload without the app's header refused", r.lines.includes("without the app's header 403")],
      ["uploaded", r.lines.some((l) => /^uploaded 20[01] with an id/.test(l))],
      ["fetched back the same", r.lines.includes("fetched back the same")],
      ["downloaded the same bytes", existsSync(file) && readFileSync(file).equals(expected)],
      ["the page stayed", r.lines.includes("still on the page true")],
      ["the app quit by itself", r.quit],
    ];
    for (const [what, ok] of found) if (!ok) r.lines.push(`FAIL: ${what}`);
    return { ...r, ok: found.every(([, ok]) => ok) };
  },
};

const wanted = process.argv.slice(2).length ? process.argv.slice(2) : Object.keys(checks);
let failed = 0;
for (const name of wanted) {
  const check = checks[name];
  if (!check) throw new Error(`no check ${name} (${Object.keys(checks).join(", ")})`);
  const copy = join(dir, name.replace(/\W/g, "-"), NAME);
  cpSync(seeded, copy, { recursive: true });
  const t0 = Date.now();
  const r = await check(copy);
  console.log(`\n${r.ok ? "passed" : "FAILED"}: ${name} (${((Date.now() - t0) / 1000).toFixed(0)} s)`);
  for (const l of r.lines) console.log(`  ${l}`);
  if (!r.ok) {
    failed++;
    console.log(r.out.split("\n").filter((l) => !/^\[test /.test(l)).slice(-60).join("\n"));
  }
  rmSync(dirname(copy), { recursive: true, force: true, maxRetries: 5, retryDelay: 1000 });
}
try { rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 1000 }); }
catch (e) { console.log(`(the folder stays: ${e.message})`); }
console.log(failed ? `\n${failed} of ${wanted.length} checks failed` : `\nall ${wanted.length} checks passed`);
process.exit(failed ? 1 : 0);
