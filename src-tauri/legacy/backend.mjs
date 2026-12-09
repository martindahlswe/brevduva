// The webview spike's backend (docs/rust-tauri-plan.md, Phase 0 step 3): the bundled PostgreSQL and NCMail's service,
// started the way src/main.ts starts them, so the Tauri window shows the very same app. Phase 1 replaces this script with
// Rust (and the service with a Node single-executable app); the spike only needs them running.
//
// The Tauri app runs it with node and these variables:
//   BREVDUVA_DATA   the data folder (the spike's own, never the installed app's)
//   BREVDUVA_TOKEN  the random token the service wants on every request (the Tauri side's proxy adds it)
// It prints one line of JSON to stdout once the service answers: {"ready":true,"origin":"http://127.0.0.1:<port>"}.
// Everything else goes to stderr. When stdin closes (the Tauri app quit or crashed) it stops the service, then PostgreSQL.
import { fork } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Postgres, freePort } from "../../src/postgres.ts";

// (run from legacy/dist after bundling: three folders up is the repository)
const root = process.env.BREVDUVA_ROOT ?? join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const DATA = process.env.BREVDUVA_DATA;
const TOKEN = process.env.BREVDUVA_TOKEN;
if (!DATA || !TOKEN) { console.error("BREVDUVA_DATA and BREVDUVA_TOKEN must be set"); process.exit(2); }
mkdirSync(join(DATA, "logs"), { recursive: true });

const log = (who) => (line) => process.stderr.write(`[${who}] ${line.replace(/\n+$/, "")}\n`);
const say = log("backend");

function postgresBin() {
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

/** The spike keeps its key in a file only this user can read; Phase 1 moves it to the keychain. */
function secretKey() {
  const file = join(DATA, "secret-key");
  if (!existsSync(file)) writeFileSync(file, randomBytes(32).toString("base64"), { mode: 0o600 });
  return readFileSync(file, "utf8").trim();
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
    NCMAIL_VERSION: JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version,
    NCMAIL_OFFLINE_DAYS: "30",
    NCMAIL_BODY_CACHE_DAYS: "0",
    NCMAIL_OFFLINE_CHANGES: "1",
    NCMAIL_UPLOAD_DIR: join(DATA, "uploads"),
    WEB_DIST: join(root, "ncmail", "apps", "web", "dist"),
  });
  const entry = join(root, "dist", "service", "server.mjs");
  if (!existsSync(entry)) throw new Error(`${entry} is missing: run node scripts/build.mjs first`);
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
      const r = await fetch(`${origin}/api/health`, { headers: { "x-ncmail-desktop": TOKEN } });
      if (r.ok) break;
    } catch { /* not listening yet */ }
    if (Date.now() > until) throw new Error("the mail service did not answer in time");
    await new Promise((r) => setTimeout(r, 200));
  }
  say("the mail service is ready");
  process.stdout.write(JSON.stringify({ ready: true, origin }) + "\n");
} catch (e) {
  say(`could not start: ${e?.stack ?? e}`);
  process.stdout.write(JSON.stringify({ ready: false, error: String(e?.message ?? e) }) + "\n");
  await stop(1);
}
