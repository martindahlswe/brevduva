// CI: the app (a bench build: cargo build --release --features bench, after pnpm build) starts on an empty data folder,
// its database and mail service come up, and its window draws the web app (checks/started.js says so). Linux needs a
// display: xvfb-run -a dbus-run-session -- node src-tauri/checks/smoke.mjs
import { spawn, execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..");
const exe = join(root, "target", "release", process.platform === "win32" ? "brevduva.exe" : "brevduva");
const data = mkdtempSync(join(tmpdir(), "brevduva-smoke-"));
const app = spawn(exe, [], { env: { ...process.env, BREVDUVA_SPIKE_DATA: data, BREVDUVA_SPIKE_SCRIPT: join(here, "started.js") }, stdio: ["ignore", "pipe", "pipe"] });
let out = "";
const done = new Promise((resolve) => {
  const take = (b) => { out += b; if (/\[test main\] done/.test(out)) resolve(true); };
  app.stdout.on("data", take);
  app.stderr.on("data", take);
  app.on("exit", () => resolve(false));
  setTimeout(() => resolve(false), 240_000);
});
const finished = await done;
const started = out.match(/\[test main\] (started: .*|not started.*)/)?.[1] ?? "no word from the page";
if (process.platform === "win32") { try { execFileSync("taskkill", ["/pid", String(app.pid), "/t", "/f"]); } catch { /* gone */ } }
else app.kill();
await new Promise((r) => setTimeout(r, 3000));
rmSync(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 1000 });
console.log(`the app: ${started}`);
if (!finished || !started.startsWith("started")) {
  console.log(out.split("\n").slice(-80).join("\n"));
  process.exit(1);
}
