// CI: the app (a bench build: node src-tauri/stage.mjs --bundle --bench, or cargo build --release --features bench, after
// pnpm build) starts on an empty data folder,
// its database and mail service come up, and its window draws the web app (checks/started.js says so). Linux needs a
// display: xvfb-run -a dbus-run-session -- node src-tauri/checks/smoke.mjs
import { spawn, execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..");
// (BREVDUVA_EXE: another build, such as the debug one)
const exe = process.env.BREVDUVA_EXE ?? join(process.env.CARGO_TARGET_DIR ? resolve(process.env.CARGO_TARGET_DIR) : join(root, "target"), "release", process.platform === "win32" ? "brevduva.exe" : "brevduva");
const data = mkdtempSync(join(tmpdir(), "brevduva-smoke-"));
// checks/started.js, then the app quits as from its menu: it stops its database and service itself
const script = join(data, "..", `${data.split(/[\\/]/).pop()}.js`);
writeFileSync(script, `window.__smokeQuit = true;\n${readFileSync(join(here, "started.js"), "utf8")}`);
const app = spawn(exe, [], { env: { ...process.env, BREVDUVA_SPIKE_DATA: data, BREVDUVA_SPIKE_SCRIPT: script }, stdio: ["ignore", "pipe", "pipe"] });
let out = "";
const done = new Promise((resolve) => {
  const take = (b) => { out += b; };
  app.stdout.on("data", take);
  app.stderr.on("data", take);
  app.on("exit", () => resolve(/\[test main\] done/.test(out)));
  // unref: the limit alone doesn't keep the check running (before, it waited out the 4 minutes after the app quit)
  setTimeout(() => resolve(false), 240_000).unref();
});
const finished = await done;
const started = out.match(/\[test main\] (started: .*|not started.*)/)?.[1] ?? "no word from the page";
if (app.exitCode === null) { // it didn't quit
  if (process.platform === "win32") { try { execFileSync("taskkill", ["/pid", String(app.pid), "/t", "/f"]); } catch { /* gone */ } }
  else app.kill();
  await new Promise((r) => setTimeout(r, 3000));
}
try { rmSync(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 1000 }); rmSync(script, { force: true }); }
catch (e) { console.log(`(the data folder stays: ${e.message})`); }
console.log(`the app: ${started}`);
if (!finished) console.log("the app did not quit by itself");
if (!finished || !started.startsWith("started")) {
  console.log(out.split("\n").slice(-80).join("\n"));
  process.exit(1);
}
