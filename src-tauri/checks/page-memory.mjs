// 1.0's page moves from the loopback proxy (http://127.0.0.1:<port>) to the app's own scheme (adapters/tauri), and what
// the page remembered (its localStorage) comes along once (pagemove.rs). This plays it as an update would: the app
// starts as 0.12 did (BREVDUVA_BACKEND=node: the launcher, PostgreSQL, the proxy) and its page remembers a value; then it
// starts as 1.0, which moves the data into SQLite and the page's memory to the scheme; then it starts once more. The page
// on the scheme says what it has, and whether its live updates (/api/events, over the app's channel) opened.
// A development build of the app (cargo build -p brevduva) and the repository's 0.12 parts (pnpm build, node
// src-tauri/legacy/build.mjs, resources/postgres). From the repository:
//   node src-tauri/checks/page-memory.mjs
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..");
const exe = process.env.BREVDUVA_EXE ?? join(root, "target", "debug", process.platform === "win32" ? "brevduva.exe" : "brevduva");
const data = mkdtempSync(join(tmpdir(), "brevduva-page-memory-"));
// a key of this run's own: the scheme's storage is the same for every development run (one origin, whatever the folder)
const value = `kept-${Date.now()}`;
const key = `brevduva:check-page-memory-${Date.now()}`;

/** One start with this script in the page; its [test main] lines. */
async function start(label, env, js) {
  const script = join(data, "..", `${data.split(/[\\/]/).pop()}-${label}.js`);
  writeFileSync(script, `(async () => {
  if (window.__check) return; window.__check = true;
  const inv = (c, a) => window.__TAURI_INTERNALS__.invoke(c, a || {});
  const say = (msg) => inv("spike_log", { msg });
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  for (let t = 0; t < 60000 && !document.querySelector(".header"); t += 200) await sleep(200);
  try { ${js} } catch (e) { await say("error " + e); }
  await say("done");
  await inv("spike_menu", { id: "tray-quit" });
})();`);
  const app = spawn(exe, [], { env: { ...process.env, ...env, BREVDUVA_SPIKE_DATA: data, BREVDUVA_SPIKE_SCRIPT: script }, stdio: ["ignore", "pipe", "pipe"] });
  let out = "";
  app.stdout.on("data", (b) => { out += b; });
  app.stderr.on("data", (b) => { out += b; });
  const quit = await new Promise((resolve) => { app.on("exit", () => resolve(true)); setTimeout(() => resolve(false), 240_000); });
  if (!quit) { app.kill(); await new Promise((r) => setTimeout(r, 3000)); }
  rmSync(script, { force: true });
  const lines = [...out.matchAll(/\[test main\] (.*)/g)].map((m) => m[1]);
  return { quit, lines, out };
}

let failed = 0;
const check = (what, ok, detail = "") => { console.log(`${ok ? "same " : "DIFF "} ${what}${detail ? `: ${detail}` : ""}`); if (!ok) failed++; };

const report = `
  await say("origin " + location.protocol + "//" + location.host);
  await say("value " + localStorage.getItem(${JSON.stringify(key)}));
  const opened = await new Promise((resolve) => {
    const es = new EventSource("/api/events");
    es.onopen = () => { es.close(); resolve("open"); };
    es.onerror = () => { es.close(); resolve("error"); };
    setTimeout(() => resolve("no answer"), 10000);
  });
  await say("events " + opened);
  const accounts = await fetch("/api/accounts").then((r) => r.status);
  await say("accounts " + accounts);
  // a request with a body (WebKitGTK hands a scheme's request bodies over only in newer versions)
  const on = !(await fetch("/api/prefs").then((r) => r.json())).notifyNewMail;
  const patched = await fetch("/api/prefs", { method: "PATCH", headers: { "content-type": "application/json" }, body: JSON.stringify({ notifyNewMail: on }) }).then((r) => r.status);
  const now = (await fetch("/api/prefs").then((r) => r.json())).notifyNewMail;
  await say("body " + (patched < 300 && now === on ? "kept" : "lost " + patched));`;

const a = await start("0.12", { BREVDUVA_BACKEND: "node" }, `localStorage.setItem(${JSON.stringify(key)}, ${JSON.stringify(value)}); await say("origin " + location.protocol + "//" + location.host);`);
check("0.12 started and quit", a.quit && a.lines.includes("done"), a.lines.join(" | "));
check("0.12's page on the loopback proxy", a.lines.some((l) => /^origin http:\/\/127\.0\.0\.1:\d+$/.test(l)));
check("0.12 kept its port", typeof JSON.parse(readFileSync(join(data, "config.json"), "utf8")).port === "number");

const b = await start("1.0", {}, report);
check("1.0 started and quit", b.quit && b.lines.includes("done"), b.lines.join(" | "));
check("1.0's page on the app's scheme", b.lines.some((l) => /^origin (brevduva-app:\/\/localhost|http:\/\/brevduva-app\.localhost)$/.test(l)));
check("the page's memory came along", b.lines.includes(`value ${value}`));
check("live updates over the app's channel", b.lines.includes("events open"));
check("the routes on the scheme", b.lines.includes("accounts 200"));
check("a request's body on the scheme", b.lines.includes("body kept"));
check("postgres/ moved and renamed", existsSync(join(data, "postgres-before-1.0")) && !existsSync(join(data, "postgres")));
check("the move is noted", JSON.parse(readFileSync(join(data, "config.json"), "utf8")).pageMemory === "moved");
check("moved once", (b.out.match(/moved to the app's own scheme/g) ?? []).length === 1);

const c = await start("1.0 again", {}, `${report}
  localStorage.removeItem(${JSON.stringify(key)});`);
check("1.0 again: the page's memory is still there", c.lines.includes(`value ${value}`), c.lines.join(" | "));
check("1.0 again: nothing read from the old origin", !/moved to the app's own scheme|trying again next start/.test(c.out));

try { rmSync(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 1000 }); } catch (e) { console.log(`(the data folder stays: ${e.message})`); }
if (failed) {
  console.log(b.out.split("\n").slice(-60).join("\n"));
  process.exit(1);
}
console.log("all the same");
