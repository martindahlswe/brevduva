// Side by side: the same requests to NCMail's service (as the app runs it: one person, with the app's token) and to the
// Rust service (adapters/http, brevduva-service), whose answers must match: status, JSON and the event stream's start.
// The routes are the ones the Rust service has so far (phase 2, docs/rust-tauri-plan.md). Needs the NCMail test stack
// (pnpm --dir ncmail test:up) and a build of the Rust service (cargo build -p brevduva-http). Run from the repository:
//   node adapters/http/conformance/compare.mjs
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { createRequire } from "node:module";

const root = join(import.meta.dirname, "..", "..", "..");
const TOKEN = "conformance-token-0123456789abcdefghijklmnopqrstuvwxyz";
const KEY = Buffer.alloc(32, 7).toString("base64");
const PG = process.env.TEST_PG_URL || "postgres://ncmail:ncmail@127.0.0.1:15432";
const data = mkdtempSync(join(tmpdir(), "brevduva-conformance-"));

// NCMail's service gets a database of its own on the test stack's PostgreSQL
const pg = createRequire(join(root, "ncmail", "apps", "api", "package.json"))("pg");
const admin = new pg.Client({ connectionString: `${PG}/ncmail_test` });
await admin.connect();
if (!(await admin.query("select 1 from pg_database where datname = 'ncmail_conformance'")).rowCount) await admin.query("create database ncmail_conformance");
await admin.end();

/** Starts a service and waits until it answers its health check (with the token). */
async function start(name, cmd, args, opts, url, header) {
  const child = spawn(cmd, args, { ...opts, stdio: ["ignore", "pipe", "pipe"] });
  let log = "";
  child.stdout.on("data", (d) => { log += d; });
  child.stderr.on("data", (d) => { log += d; });
  for (let i = 0; i < 300; i++) {
    const u = typeof url === "function" ? url(log) : url;
    if (u) {
      try { if ((await fetch(`${u}/api/health`, { headers: { [header]: TOKEN } })).ok) return { name, url: u, header, child }; } catch { /* not yet */ }
    }
    if (child.exitCode !== null) break;
    await new Promise((r) => setTimeout(r, 200));
  }
  child.kill();
  throw new Error(`${name} did not start:\n${log}`);
}

const node = await start("NCMail", process.execPath, ["--import", "tsx", "src/server.ts"], {
  cwd: join(root, "ncmail", "apps", "api"),
  env: { ...process.env, DATABASE_URL: `${PG}/ncmail_conformance`, SECRET_KEY: KEY, API_PORT: "4191", NCMAIL_DESKTOP_TOKEN: TOKEN, NEXTCLOUD_URL: "" },
}, "http://127.0.0.1:4191", "x-ncmail-desktop");
const rust = await start("Rust", join(root, "target", "debug", "brevduva-service"), [], {
  env: { ...process.env, BREVDUVA_DATA: data, BREVDUVA_KEY: KEY, BREVDUVA_TOKEN: TOKEN, BREVDUVA_PORT: "0" },
}, (log) => log.match(/listening on (http:\/\/\S+)/)?.[1], "x-brevduva-desktop");

/** One request to a service, with the token (`ok`), another token, or none. */
async function ask(svc, path, token) {
  const headers = token === "ok" ? { [svc.header]: TOKEN } : token === "wrong" ? { [svc.header]: TOKEN.slice(0, -1) + "!" } : {};
  const r = await fetch(`${svc.url}${path}`, { headers, signal: AbortSignal.timeout(5000) });
  if (r.headers.get("content-type")?.startsWith("text/event-stream")) {
    const reader = r.body.getReader();
    const { value } = await reader.read();
    await reader.cancel();
    return { status: r.status, stream: new TextDecoder().decode(value), cacheControl: r.headers.get("cache-control") };
  }
  const text = await r.text();
  return { status: r.status, body: text ? JSON.parse(text) : undefined };
}

// what may differ: each service's own version
const strip = (a) => (a.body && typeof a.body.version === "string" ? { ...a, body: { ...a.body, version: "(version)" } } : a);

const checks = [
  ...["/api/health", "/api/auth/me", "/api/events", "/api/accounts"].flatMap((p) => [[p, "none"], [p, "wrong"]]),
  ["/api/health", "ok"],
  ["/api/auth/me", "ok"],
  ["/api/events", "ok"],
];
let failed = 0;
try {
  for (const [path, token] of checks) {
    const [a, b] = [strip(await ask(node, path, token)), strip(await ask(rust, path, token))];
    const same = isDeepStrictEqual(a, b);
    if (!same) failed++;
    console.log(`${same ? "same" : "DIFFERENT"}  ${path} (token: ${token})${same ? "" : `\n  NCMail: ${JSON.stringify(a)}\n  Rust:   ${JSON.stringify(b)}`}`);
  }
} finally {
  node.child.kill();
  rust.child.kill();
  rmSync(data, { recursive: true, force: true });
}
console.log(failed ? `${failed} of ${checks.length} answers differ` : `all ${checks.length} answers are the same`);
process.exit(failed ? 1 : 0);
