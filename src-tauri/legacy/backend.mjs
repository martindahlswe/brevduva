// The webview spike's backend (docs/rust-tauri-plan.md, Phase 0 step 3): the bundled PostgreSQL and NCMail's service,
// started the way src/main.ts starts them, so the Tauri window shows the very same app. Phase 1 replaces this script with
// Rust (and the service with a Node single-executable app); the spike only needs them running.
//
// The Tauri app runs it with node and these variables:
//   BREVDUVA_DATA   the data folder (in a release build the Electron app's own: see secretKey for what is read there)
//   BREVDUVA_TOKEN  the random token the service wants on every request (the Tauri side's proxy adds it)
// It prints one line of JSON to stdout once the service answers: {"ready":true,"origin":"http://127.0.0.1:<port>"}.
// Everything else goes to stderr. When stdin closes (the Tauri app quit or crashed) it stops the service, then PostgreSQL.
import { fork } from "node:child_process";
import { randomBytes } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, readFileSync, renameSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { certSource, syncCertStore } from "../../src/certstore.ts";
import { Postgres, freePort } from "../../src/postgres.ts";
import { readSafeStorage } from "./safestorage.mjs";

// (run from legacy/dist after bundling: three folders up is the repository)
const root = process.env.BREVDUVA_ROOT ?? join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const DATA = process.env.BREVDUVA_DATA;
const TOKEN = process.env.BREVDUVA_TOKEN;
if (!DATA || !TOKEN) { console.error("BREVDUVA_DATA and BREVDUVA_TOKEN must be set"); process.exit(2); }
mkdirSync(join(DATA, "logs"), { recursive: true });

// Each part's output goes to its file in the logs folder, as under Electron (desktop.log, postgres.log, service.log),
// and to stderr.
const files = { backend: "desktop.log", postgres: "postgres.log", service: "service.log" };
const log = (who) => {
  const path = join(DATA, "logs", files[who]);
  try { if (statSync(path).size > 10 * 1024 * 1024) renameSync(path, `${path}.1`); } catch { /* no file yet */ }
  return (line) => {
    const l = line.replace(/\n+$/, "");
    process.stderr.write(`[${who}] ${l}\n`);
    try { appendFileSync(path, `${new Date().toISOString()} ${who === "backend" ? "[tauri] " : ""}${l}\n`); } catch { /* disk full */ }
  };
};
const say = log("backend");

// People's certificates from the keychain or certificate store, for the service to trust their signed mail (src/certstore.ts,
// as the Electron app does it): read at the start, every ten minutes and when the window comes to the front.
const TRUSTED_CERTS = join(DATA, "trusted-certs.pem");
function refreshCerts() {
  syncCertStore(TRUSTED_CERTS)
    .then((n) => { if (n !== null) say(`${n} certificates from ${certSource}`); })
    .catch((e) => say(`could not read ${certSource}: ${String(e?.message ?? e).split("\n")[0]}`));
}

// Where the parts are. A bundled app says (BREVDUVA_PG_BIN, BREVDUVA_SERVICE, BREVDUVA_WEB, BREVDUVA_VERSION: the
// app's resources); otherwise they're found in the repository, as built by scripts/build.mjs.
function postgresBin() {
  if (process.env.BREVDUVA_PG_BIN) return process.env.BREVDUVA_PG_BIN;
  const plat = process.platform === "win32" ? "windows" : process.platform;
  const pkg = `@embedded-postgres/${plat}-${process.arch}`;
  const require = createRequire(join(root, "package.json"));
  return join(dirname(require.resolve(pkg)), "..", "native", "bin");
}

function socketDir() {
  const inData = join(DATA, "run");
  if (Buffer.byteLength(join(inData, ".s.PGSQL.5432")) < 100) return inData;
  return join(tmpdir(), `brevduva-spike-${process.getuid?.() ?? "user"}`);
}

/**
 * The key that encrypts stored passwords. The shell hands it over (BREVDUVA_SECRET_KEY) once it keeps it in its own
 * keychain entry (keystore.rs); until then it's found where the Electron app keeps it (src/main.ts):
 * - `secret-key`: a plain file (no keychain).
 * - `secret-key.enc`: encrypted by Electron's safeStorage (safestorage.mjs: the keychain on macOS, the Windows user's
 *   DPAPI key in Local State, the keyring or Chromium's fixed key on Linux). Read only: nothing is written back, so the
 *   Electron app keeps working with the same folder. (Stage 1 moves this into the Rust shell and its own keychain item.)
 * - neither: a new folder, and a new key in a plain file, as Electron does when the keychain can't be used.
 */
/** Set when the key was read from Electron's safeStorage: the ready line hands it to the shell to keep (never a log). */
let keyForShell = null;
function secretKey() {
  const plain = join(DATA, "secret-key");
  const enc = join(DATA, "secret-key.enc");
  let key;
  if (process.env.BREVDUVA_SECRET_KEY) { key = process.env.BREVDUVA_SECRET_KEY; say("the key came from the app's own keychain entry"); }
  else if (existsSync(plain)) key = readFileSync(plain, "utf8").trim();
  else if (existsSync(enc)) key = keyForShell = safeStorageKey(enc);
  else {
    key = randomBytes(32).toString("base64");
    writeFileSync(plain, key, { mode: 0o600 });
  }
  if (Buffer.from(key, "base64").length !== 32) throw new Error(`the key in ${DATA} is not one Brevduva made`);
  return key;
}

function safeStorageKey(file) {
  // the installed app's names are "Brevduva", its development build's "Electron"
  const names = basename(DATA).endsWith("(development)") ? ["Electron", "Brevduva"] : ["Brevduva", "Electron"];
  const { text, how } = readSafeStorage(file, { names, profile: DATA });
  say(`read the key with ${how}`);
  return text;
}

const pg = new Postgres({ binDir: postgresBin(), dataDir: join(DATA, "postgres"), socketDir: socketDir(), log: log("postgres") });
let service = null;
let stopping = false;

async function stop(code = 0) {
  if (stopping) return;
  stopping = true;
  say("stopping");
  if (service) {
    const s = service;
    const gone = new Promise((r) => s.once("exit", r));
    s.kill();
    await Promise.race([gone, new Promise((r) => setTimeout(r, 5000))]);
  }
  await pg.stop().catch((e) => say(`stopping PostgreSQL: ${e}`));
  process.exit(code);
}
// lines from the shell: "certs" when the window comes to the front
let stdinRest = "";
process.stdin.on("data", (b) => {
  const lines = (stdinRest + b.toString()).split("\n");
  stdinRest = lines.pop();
  for (const l of lines) if (l.trim() === "certs" && service) refreshCerts();
});
process.stdin.on("end", () => void stop());
process.stdin.on("close", () => void stop());
process.stdin.resume();
for (const sig of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(sig, () => void stop());

try {
  await pg.init();
  await pg.start();
  await pg.ensureDatabase("ncmail");

  const port = await freePort();
  const origin = `http://127.0.0.1:${port}`;
  const env = {};
  for (const [k, v] of Object.entries(process.env)) if (v !== undefined && !/^(NCMAIL_|NEXTCLOUD_|SECRET_KEY|DATABASE_URL|API_|WEB_DIST|PG|BREVDUVA_)/.test(k)) env[k] = v;
  Object.assign(env, {
    NODE_ENV: "production",
    DATABASE_URL: pg.url("ncmail"),
    API_HOST: "127.0.0.1",
    API_PORT: String(port),
    SECRET_KEY: secretKey(),
    NCMAIL_DESKTOP_TOKEN: TOKEN,
    NCMAIL_VERSION: process.env.BREVDUVA_VERSION ?? JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version,
    NCMAIL_OFFLINE_DAYS: "30",
    NCMAIL_BODY_CACHE_DAYS: "0",
    NCMAIL_OFFLINE_CHANGES: "1",
    NCMAIL_UPLOAD_DIR: join(DATA, "uploads"),
    NCMAIL_TRUSTED_CERTS: TRUSTED_CERTS,
    NCMAIL_TRUSTED_CERTS_SOURCE: certSource,
    WEB_DIST: process.env.BREVDUVA_WEB ?? join(root, "ui", "dist"),
  });
  const entry = process.env.BREVDUVA_SERVICE ?? join(root, "dist", "service", "server.mjs");
  if (!existsSync(entry)) throw new Error(`${entry} is missing: run node scripts/build.mjs first`);
  refreshCerts();
  setInterval(() => refreshCerts(), 10 * 60_000).unref();
  say(`starting the mail service on ${origin}`);
  service = fork(entry, [], { env, stdio: ["ignore", "pipe", "pipe", "ipc"] });
  const out = log("service");
  service.stdout.on("data", (b) => { for (const l of b.toString().split("\n")) if (l.trim()) out(l); });
  service.stderr.on("data", (b) => { for (const l of b.toString().split("\n")) if (l.trim()) out(l); });
  service.on("exit", (code) => { service = null; say(`the mail service stopped (exit code ${code})`); if (!stopping) void stop(1); });

  const until = Date.now() + 120_000;
  for (;;) {
    if (!service) throw new Error("the mail service did not start");
    try {
      const r = await fetch(`${origin}/api/health`, { headers: { "x-brevduva-desktop": TOKEN } });
      if (r.ok) break;
    } catch { /* not listening yet */ }
    if (Date.now() > until) throw new Error("the mail service did not answer in time");
    await new Promise((r) => setTimeout(r, 200));
  }
  say("the mail service is ready");
  // the certificate store: now, then every ten minutes (and when the window comes to the front: "certs" on stdin)
  refreshCerts();
  setInterval(() => { if (service) refreshCerts(); }, 10 * 60_000).unref();
  process.stdout.write(JSON.stringify({ ready: true, origin, ...(keyForShell ? { key: keyForShell } : {}) }) + "\n");
} catch (e) {
  say(`could not start: ${e?.stack ?? e}`);
  process.stdout.write(JSON.stringify({ ready: false, error: String(e?.message ?? e) }) + "\n");
  await stop(1);
}
