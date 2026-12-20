// Runs checks/upload-download.js in the app on an empty data folder and compares the downloaded file with what the page
// sent. From the repository, with a development build (cargo build -p brevduva) or BREVDUVA_EXE:
//   node src-tauri/checks/scheme-files.mjs
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const exe = process.env.BREVDUVA_EXE ?? join(here, "..", "..", "target", "debug", process.platform === "win32" ? "brevduva.exe" : "brevduva");
const dir = mkdtempSync(join(tmpdir(), "brevduva-files-"));
const data = join(dir, "data");
const downloads = join(dir, "downloads");
mkdirSync(downloads);
const app = spawn(exe, [], { env: { ...process.env, BREVDUVA_SPIKE_DATA: data, BREVDUVA_SPIKE_DOWNLOADS: downloads, BREVDUVA_SPIKE_SCRIPT: join(here, "upload-download.js") }, stdio: ["ignore", "pipe", "pipe"] });
let out = "";
app.stdout.on("data", (b) => { out += b; });
app.stderr.on("data", (b) => { out += b; });
const quit = await new Promise((resolve) => { app.on("exit", () => resolve(true)); setTimeout(() => resolve(false), 180_000); });
if (!quit) app.kill();
const lines = [...out.matchAll(/\[test main\] (.*)/g)].map((m) => m[1]);
const file = join(downloads, "scheme-check.bin");
const expected = Buffer.from(new Uint8Array(2 * 1024 * 1024).map((_, i) => (i * 7) % 251));
const checks = [
  ["an upload without the app's header refused", lines.includes("without the app's header 403")],
  ["uploaded", lines.some((l) => l.startsWith("uploaded 201 with an id") || l.startsWith("uploaded 200 with an id"))],
  ["fetched back the same", lines.includes("fetched back the same")],
  ["downloaded to the folder", existsSync(file)],
  ["downloaded the same bytes", existsSync(file) && readFileSync(file).equals(expected)],
  ["the page stayed", lines.includes("still on the page true")],
  ["the app quit by itself", quit],
];
let failed = 0;
for (const [what, ok] of checks) { console.log(`${ok ? "same " : "DIFF "} ${what}`); if (!ok) failed++; }
rmSync(dir, { recursive: true, force: true });
if (failed) { console.log(lines.join("\n")); console.log(out.split("\n").filter((l) => /download|refused|error/i.test(l)).slice(-20).join("\n")); process.exit(1); }
console.log("all the same");
