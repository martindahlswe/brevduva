// Pictures of every theme in both shells, side by side (docs/history/webview-spike.md). From src-tauri/:
//   node checks/capture-themes.mjs <dir> [script]   (needs <dir>/seeded, a seeded data folder, and the bench build: BREVDUVA_BENCH_SEED)
// The script is themes.js (every theme) by default, or views.js (every view and Settings page).
// Runs checks/themes.js in each shell; each time the script says "capture <theme>" the page is photographed by its own
// engine, needing no screen-recording permission: the Tauri spike with WebKit's snapshot (spike_snapshot), Electron
// with Chromium's (DevTools). The pictures go to <dir>/shots as <theme>-tauri.png and <theme>-electron.png, both
// scaled to the same width. They show the page, not the window's frame or the translucency behind it.
import { spawn, execFileSync } from "node:child_process";
import { readFileSync, readdirSync, rmSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const tauriDir = resolve(here, "..");
const repo = resolve(tauriDir, "..");
const dir = resolve(process.argv[2] ?? ".");
const shots = join(dir, "shots");
mkdirSync(shots, { recursive: true });
const scriptName = process.argv[3] ?? "themes.js";
const script = readFileSync(join(here, scriptName), "utf8");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const NAME = "Brevduva (development)";

function freshCopy(which) {
  const root = join(dir, `themes-${which}`);
  rmSync(root, { recursive: true, force: true });
  mkdirSync(root, { recursive: true });
  execFileSync("cp", ["-c", "-R", join(dir, "seeded", NAME), join(root, NAME)]);
  return root;
}
function stop(child) {
  return new Promise((r) => {
    if (child.exitCode !== null) return r();
    child.once("exit", r);
    try { process.kill(-child.pid, "SIGTERM"); } catch { child.kill("SIGTERM"); }
    setTimeout(() => { try { process.kill(-child.pid, "SIGKILL"); } catch {} r(); }, 10_000);
  });
}
const themeOf = (line) => line.match(/^capture (\S+)/)?.[1];

async function tauri() {
  const root = freshCopy("tauri");
  const child = spawn(join(repo, "target", "release", "brevduva"), [], {
    detached: true, stdio: ["ignore", "ignore", "pipe"],
    env: { ...process.env, BREVDUVA_SPIKE_DATA: join(root, NAME), BREVDUVA_SPIKE_SCRIPT: join(here, scriptName), BREVDUVA_SPIKE_SHOTS: shots },
  });
  let buf = "";
  await Promise.race([sleep(600_000), new Promise((r) => child.stderr.on("data", (b) => {
    buf += b;
    for (let n; (n = buf.indexOf("\n")) >= 0;) {
      const l = buf.slice(0, n); buf = buf.slice(n + 1);
      const m = l.match(/^\[test main\] (.*)$/);
      if (!m) continue;
      console.log(`tauri: ${m[1]}`);
      if (/^(done|failed)/.test(m[1])) r();
    }
  }))]);
  await stop(child);
}

async function electron() {
  const root = freshCopy("electron");
  const port = 9334;
  const child = spawn(join(repo, "node_modules", ".bin", "electron"), [".", `--remote-debugging-port=${port}`], {
    cwd: repo, detached: true, stdio: "ignore", env: { ...process.env, BREVDUVA_DATA_ROOT: root },
  });
  const until = Date.now() + 600_000;
  let seen = 0;
  try {
    while (Date.now() < until) {
      // the page can be a new one after each reload, or a new window after the macOS look is switched: look it up each time
      let list = [];
      try { list = await (await fetch(`http://127.0.0.1:${port}/json`)).json(); } catch {}
      const page = list.find((p) => p.type === "page" && /^http:\/\/127\.0\.0\.1:\d+\//.test(p.url));
      if (!page) { await sleep(200); continue; }
      const ws = new WebSocket(page.webSocketDebuggerUrl);
      try {
        await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
        let id = 0;
        const pending = new Map();
        ws.onmessage = (e) => { const m = JSON.parse(e.data); pending.get(m.id)?.(m); pending.delete(m.id); };
        ws.onclose = () => { for (const f of pending.values()) f({}); pending.clear(); };
        const call = (method, params) => new Promise((r) => { const n = ++id; pending.set(n, r); ws.send(JSON.stringify({ id: n, method, params })); setTimeout(() => r({}), 10_000); });
        const evaluate = (expression) => new Promise((r) => { const n = ++id; pending.set(n, r); ws.send(JSON.stringify({ id: n, method: "Runtime.evaluate", params: { expression, returnByValue: true } })); setTimeout(() => r({}), 5000); });
        for (;;) {
          const ready = await evaluate("document.readyState === 'complete' && !!document.querySelector('#root')");
          if (ready.result?.result?.value) break;
          if (ws.readyState !== 1) throw new Error("closed");
          await sleep(100);
        }
        await evaluate(script);
        for (;;) {
          const r = await evaluate("JSON.stringify(window.__bench || null)");
          if (r.result === undefined) throw new Error("the page went away"); // reloaded
          const b = JSON.parse(r.result?.result?.value ?? "null");
          if (!b) throw new Error("reloaded");
          for (const l of b.lines) {
            console.log(`electron: ${l}`);
            const t = themeOf(l);
            if (t) {
              const shot = await call("Page.captureScreenshot", { format: "png" });
              if (shot.result?.data) { writeFileSync(join(shots, `${t}-electron.png`), Buffer.from(shot.result.data, "base64")); console.log(`  ${t}-electron.png`); }
              else console.log(`  no picture of ${t}`);
            }
            if (/^(done|failed)/.test(l)) { seen = -1; break; }
          }
          b.lines.length && await evaluate("window.__bench.lines = []");
          if (seen < 0) break;
          await sleep(150);
        }
      } catch { /* the page reloaded: find it again */ }
      try { ws.close(); } catch {}
      if (seen < 0) break;
      await sleep(300);
    }
  } finally { await stop(child); }
}

await tauri();
await sleep(3000);
await electron();
// the same format and width for both, for looking at them side by side
for (const f of readdirSync(shots)) {
  const p = join(shots, f);
  if (f.endsWith(".tiff")) { execFileSync("sips", ["-s", "format", "png", p, "--out", p.replace(/\.tiff$/, ".png")], { stdio: "ignore" }); rmSync(p); }
}
for (const f of readdirSync(shots)) if (f.endsWith(".png")) execFileSync("sips", ["--resampleWidth", "1280", join(shots, f)], { stdio: "ignore" });
console.log(`pictures in ${shots}`);
