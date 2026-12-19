// Runs checks/heavy-screens.js in both shells, a few times each, on fresh copies of a seeded data folder, and prints the
// results side by side (docs/history/webview-spike.md). From src-tauri/:
//   a seeded data folder in <dir>/seeded/"Brevduva (development)" (until 1.3 made by legacy/seed.mjs on PostgreSQL; now a
//   bench build seeds an Inbox itself with BREVDUVA_BENCH_SEED, core/src/seed.rs)
//   cargo build --release --features bench
//   node checks/bench-heavy.mjs <dir> [runs] [script in checks/, heavy-screens.js by default]
// Tauri: the release build with the `bench` feature, its test hook running the script. Electron: the repository's
// development build (node scripts/build.mjs), the script sent over the DevTools protocol.
import { spawn, execFileSync } from "node:child_process";
import { cpSync, readFileSync, rmSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const tauriDir = resolve(here, "..");
const repo = resolve(tauriDir, "..");
const dir = resolve(process.argv[2] ?? ".");
const runs = Number(process.argv[3] ?? 3);
const scriptName = process.argv[4] ?? "heavy-screens.js";
const script = readFileSync(join(here, scriptName), "utf8");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const NAME = "Brevduva (development)";

function freshCopy(which, i) {
  const root = join(dir, `run-${which}-${i}`);
  rmSync(root, { recursive: true, force: true });
  mkdirSync(root, { recursive: true });
  if (process.platform === "win32") cpSync(join(dir, "seeded", NAME), join(root, NAME), { recursive: true });
  else execFileSync("cp", [process.platform === "darwin" ? "-c" : "-a", "-R", join(dir, "seeded", NAME), join(root, NAME)]); // on a Mac an APFS clone: instant
  return root;
}

function stop(child) {
  return new Promise((r) => {
    if (child.exitCode !== null) return r();
    child.once("exit", r);
    if (process.platform === "win32") { // no process groups: end the tree (the backend, PostgreSQL, the webview's processes)
      try { execFileSync("taskkill", ["/T", "/F", "/PID", String(child.pid)], { stdio: "ignore" }); } catch {}
      // pg_ctl starts PostgreSQL outside the tree, and a killed shell doesn't stop it: end it and the service (every
      // node.exe but this one), or the next run finds the data folder in use
      try {
        execFileSync("powershell.exe", ["-NoProfile", "-Command",
          `Get-Process postgres -EA SilentlyContinue | Stop-Process -Force; Get-Process node -EA SilentlyContinue | ? Id -ne ${process.pid} | Stop-Process -Force`], { stdio: "ignore" });
      } catch {}
      return setTimeout(r, 3000);
    }
    try { process.kill(-child.pid, "SIGTERM"); } catch { child.kill("SIGTERM"); }
    setTimeout(() => { try { process.kill(-child.pid, "SIGKILL"); } catch {} r(); }, 10_000);
  });
}

async function tauri(i) {
  const root = freshCopy("tauri", i);
  const lines = [];
  const t0 = Date.now();
  const child = spawn(join(repo, "target", "release", process.platform === "win32" ? "brevduva.exe" : "brevduva"), [], {
    detached: true, stdio: ["ignore", "ignore", "pipe"],
    env: { ...process.env, BREVDUVA_SPIKE_DATA: join(root, NAME), BREVDUVA_SPIKE_SCRIPT: join(here, scriptName) },
  });
  let buf = "";
  const full = [];
  const done = new Promise((r) => child.stderr.on("data", (b) => {
    full.push(b);
    buf += b;
    for (let n; (n = buf.indexOf("\n")) >= 0;) {
      const l = buf.slice(0, n); buf = buf.slice(n + 1);
      const m = l.match(/^\[test main\] (.*)$/);
      if (m) { lines.push(m[1]); if (/^(done|failed)/.test(m[1])) r(); }
    }
  }));
  await Promise.race([done, sleep(240_000)]);
  await stop(child);
  writeFileSync(join(root, "tauri.log"), Buffer.concat(full)); // kept, for when a run reports nothing
  rmSync(join(root, NAME), { recursive: true, force: true }); // the copy of the data folder isn't (it's large)
  return { t0, lines };
}

async function cdp(port) {
  for (let k = 0; k < 600; k++) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
      const page = list.find((p) => p.type === "page" && /^http:\/\/127\.0\.0\.1:\d+\//.test(p.url));
      if (page) return page.webSocketDebuggerUrl;
    } catch { /* not up yet */ }
    await sleep(100);
  }
  throw new Error("no DevTools page");
}

async function electron(i) {
  const root = freshCopy("electron", i);
  const port = 9333;
  const t0 = Date.now();
  const bin = process.env.BENCH_ELECTRON ?? join(repo, "node_modules", ".bin", "electron");
  const extra = process.platform === "linux" ? ["--no-sandbox"] : []; // a container has no user namespaces for Chromium's sandbox
  const child = spawn(bin, [".", `--remote-debugging-port=${port}`, ...extra], {
    cwd: repo, detached: true, stdio: "ignore", env: { ...process.env, BREVDUVA_DATA_ROOT: root },
  });
  const lines = [];
  try {
    const ws = new WebSocket(await cdp(port));
    await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
    let id = 0;
    const pending = new Map();
    ws.onmessage = (e) => { const m = JSON.parse(e.data); pending.get(m.id)?.(m); pending.delete(m.id); };
    const evaluate = (expression) => new Promise((r) => { const n = ++id; pending.set(n, r); ws.send(JSON.stringify({ id: n, method: "Runtime.evaluate", params: { expression, returnByValue: true } })); });
    // the page's own document (not the splash), then the script
    for (let k = 0; k < 600; k++) {
      const r = await evaluate("document.readyState === 'complete' && !!document.querySelector('#root, .app')");
      if (r.result?.result?.value) break;
      await sleep(100);
    }
    await evaluate(script);
    for (let k = 0; k < 2400; k++) {
      const r = await evaluate("JSON.stringify(window.__bench || null)");
      const b = JSON.parse(r.result?.result?.value ?? "null");
      if (b?.done) { lines.push(...b.lines); break; }
      if (!b) await evaluate(script); // the page loaded again: start over
      await sleep(100);
    }
    ws.close();
  } catch (e) { lines.push(`failed: ${e.message}`); }
  await stop(child);
  rmSync(join(root, NAME), { recursive: true, force: true });
  return { t0, lines };
}

// BENCH_ONLY=tauri or electron runs one shell; BENCH_ELECTRON names another Electron binary (the Linux container's)
const shells = [["tauri", tauri], ["electron", electron]].filter(([w]) => !process.env.BENCH_ONLY || process.env.BENCH_ONLY === w);
const results = [];
for (let i = 1; i <= runs; i++) {
  for (const [which, run] of shells) {
    const r = await run(i);
    const at = r.lines.map((l) => l.match(/\(at (\d+)\)/)).find(Boolean);
    const launch = at ? ` launch to list ${((Number(at[1]) - r.t0) / 1000).toFixed(1)} s;` : "";
    console.log(`\n${which} #${i}:${launch}`);
    for (const l of r.lines) console.log(`  ${l}`);
    results.push({ which, i, t0: r.t0, lines: r.lines });
    await sleep(3000);
  }
}
writeFileSync(join(dir, `results-${scriptName.replace(/\.js$/, "")}.json`), JSON.stringify(results, null, 2));
