// Makes the menu bar and tray icons in assets/tray/ from assets/trayTemplate.svg and assets/icon.svg (src-tauri/src/tray.rs
// builds them into the app). Run when either SVG changes, and commit the result:
//   node scripts/tray-icons.mjs [--out <folder>]
// It draws them on a canvas in a Chrome, Chromium or Edge already on this computer (headless, through the DevTools
// protocol, with nothing to install; BREVDUVA_CHROME names another browser), as the Electron app it came from did.
// - trayTemplate.png, @2x: the Mac menu bar icon (a template image).
// - tray.png, @2x: the Windows and Linux tray icon; tray-<n>.png, @2x: the same with a count (1 to 9, and 9+).
// - overlay-<n>.png, @2x: the count alone, for the Windows taskbar button.
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const build = join(dirname(fileURLToPath(import.meta.url)), "..", "assets");
const COUNTS = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "9+"];

/** Every picture to make: its file name, the SVG it starts from (or none), its size in pixels, its count (or none). */
export function pictures() {
  const out = [];
  for (const [scale, suffix] of [[1, ""], [2, "@2x"]]) {
    out.push({ name: `trayTemplate${suffix}.png`, svg: "trayTemplate.svg", size: 18 * scale, count: null, badgeOnly: false });
    out.push({ name: `tray${suffix}.png`, svg: "icon.svg", size: 16 * scale, count: null, badgeOnly: false });
    for (const n of COUNTS) {
      const name = n === "9+" ? "9plus" : n;
      out.push({ name: `tray-${name}${suffix}.png`, svg: "icon.svg", size: 16 * scale, count: n, badgeOnly: false });
      out.push({ name: `overlay-${name}${suffix}.png`, svg: null, size: 16 * scale, count: n, badgeOnly: true });
    }
  }
  return out;
}

/** Where a Chromium browser may be on this system, the one BREVDUVA_CHROME names first. */
export function browserCandidates(platform = process.platform, env = process.env) {
  const named = env.BREVDUVA_CHROME ? [env.BREVDUVA_CHROME] : [];
  if (platform === "darwin") {
    return [...named, ...["Google Chrome", "Chromium", "Microsoft Edge", "Brave Browser"].map((a) => `/Applications/${a}.app/Contents/MacOS/${a}`)];
  }
  if (platform === "win32") {
    const roots = [env.PROGRAMFILES, env["PROGRAMFILES(X86)"], env.LOCALAPPDATA].filter(Boolean);
    return [...named, ...roots.flatMap((r) => [join(r, "Google", "Chrome", "Application", "chrome.exe"), join(r, "Microsoft", "Edge", "Application", "msedge.exe")])];
  }
  return [...named, ...["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "microsoft-edge"].flatMap((b) => ["/usr/bin/", "/usr/local/bin/", "/snap/bin/"].map((d) => d + b))];
}

/** The script the page runs for one picture: a PNG data URL of it, drawn as the Electron version drew it. */
export function drawScript({ src, size, count, badgeOnly }) {
  return `(async () => {
    const c = document.createElement("canvas"); c.width = c.height = ${size};
    const g = c.getContext("2d");
    const src = ${JSON.stringify(src)};
    if (src) { const i = new Image(); i.src = src; await i.decode(); g.drawImage(i, 0, 0, ${size}, ${size}); }
    const count = ${JSON.stringify(count)};
    if (count) {
      const s = ${size}, r = ${badgeOnly} ? s / 2 : s * 0.3, wide = count.length > 1;
      const cx = ${badgeOnly} ? s / 2 : s - r, cy = ${badgeOnly} ? s / 2 : r;
      g.fillStyle = "#c42b1c";
      g.beginPath();
      if (wide && !${badgeOnly}) { g.roundRect(s - r * 2.6, 0, r * 2.6, r * 2, r); } else g.arc(cx, cy, r, 0, Math.PI * 2);
      g.fill();
      g.fillStyle = "#fff";
      g.font = "700 " + Math.round(r * (wide ? 1.05 : 1.35)) + "px -apple-system, 'Segoe UI', system-ui, sans-serif";
      g.textAlign = "center"; g.textBaseline = "middle";
      g.fillText(count, wide && !${badgeOnly} ? s - r * 1.3 : cx, cy + r * 0.08);
    }
    return c.toDataURL("image/png");
  })()`;
}

/** Starts the browser headless with a profile of its own; resolves to it and its DevTools address. */
function launch(exe) {
  const profile = mkdtempSync(join(tmpdir(), "brevduva-tray-icons-"));
  const args = ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "--no-default-browser-check", "--disable-extensions", "--disable-sync", "--disable-background-networking", "about:blank"];
  const browser = spawn(exe, args, { stdio: ["ignore", "ignore", "pipe"] });
  return new Promise((resolve, reject) => {
    let err = "";
    const timer = setTimeout(() => { browser.kill(); reject(new Error(`the browser did not start: ${err.trim()}`)); }, 30_000);
    browser.stderr.on("data", (d) => {
      err += d;
      const m = /DevTools listening on (ws:\/\/\S+)/.exec(err);
      if (m) { clearTimeout(timer); resolve({ browser, ws: m[1], profile }); }
    });
    browser.on("error", (e) => { clearTimeout(timer); reject(e); });
    browser.on("exit", (code) => { clearTimeout(timer); reject(new Error(`the browser quit (${code}): ${err.trim()}`)); });
  });
}

/** A DevTools connection: send(method, params, sessionId) answers with the result. */
function connect(url) {
  const ws = new WebSocket(url);
  let id = 0;
  const waiting = new Map();
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    const w = waiting.get(m.id);
    if (!w) return;
    waiting.delete(m.id);
    m.error ? w.reject(new Error(m.error.message)) : w.resolve(m.result);
  };
  const send = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
    waiting.set(++id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
  });
  return new Promise((resolve, reject) => {
    ws.onopen = () => resolve({ send, close: () => ws.close() });
    ws.onerror = () => reject(new Error(`could not reach the browser at ${url}`));
  });
}

async function main() {
  const at = process.argv.indexOf("--out");
  const out = at > 0 ? process.argv[at + 1] : join(build, "tray");
  const exe = browserCandidates().find((p) => existsSync(p));
  if (!exe) {
    console.error("No Chrome, Chromium or Edge found: set BREVDUVA_CHROME to one.");
    process.exit(1);
  }
  const svg = (f) => `data:image/svg+xml;base64,${readFileSync(join(build, f)).toString("base64")}`;
  const { browser, ws, profile } = await launch(exe);
  try {
    const cdp = await connect(ws);
    const { targetId } = await cdp.send("Target.createTarget", { url: "about:blank" });
    const { sessionId } = await cdp.send("Target.attachToTarget", { targetId, flatten: true });
    mkdirSync(out, { recursive: true });
    for (const p of pictures()) {
      const { result, exceptionDetails } = await cdp.send("Runtime.evaluate", { expression: drawScript({ ...p, src: p.svg && svg(p.svg) }), awaitPromise: true, returnByValue: true }, sessionId);
      if (exceptionDetails) throw new Error(`${p.name}: ${exceptionDetails.exception?.description ?? exceptionDetails.text}`);
      writeFileSync(join(out, p.name), Buffer.from(result.value.split(",")[1], "base64"));
    }
    cdp.close();
    console.log(`wrote ${pictures().length} tray icons to ${out} (drawn in ${exe})`);
  } finally {
    browser.kill();
    await new Promise((r) => (browser.exitCode === null ? browser.on("exit", r) : r()));
    rmSync(profile, { recursive: true, force: true });
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) await main();
