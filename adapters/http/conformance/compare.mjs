// Side by side: the same requests to NCMail's service (as the app runs it: one person, with the app's token) and to the
// Rust service (adapters/http, brevduva-service), whose answers must match: status, JSON and the event stream's start.
// The routes are the ones the Rust service has so far (phase 2, docs/rust-tauri-plan.md); step 2's run as one story
// against the test stack's mail servers (add an account, its identities, edit it, remove it). Ids and times differ by
// nature: each service's ids are numbered in the order they first appear, and times are left out. Needs the NCMail test
// stack (pnpm --dir ncmail test:up) and a build of the Rust service (cargo build -p brevduva-http). Run from the
// repository:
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
// a fresh one each run, as the Rust service gets a fresh data folder
await admin.query("drop database if exists ncmail_conformance with (force)");
await admin.query("create database ncmail_conformance");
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
async function ask(svc, path, token, method = "GET", body) {
  const headers = token === "ok" ? { [svc.header]: TOKEN } : token === "wrong" ? { [svc.header]: TOKEN.slice(0, -1) + "!" } : {};
  if (body !== undefined) headers["content-type"] = "application/json";
  const r = await fetch(`${svc.url}${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body), signal: AbortSignal.timeout(30000) });
  if (r.headers.get("content-type")?.startsWith("text/event-stream")) {
    const reader = r.body.getReader();
    const { value } = await reader.read();
    await reader.cancel();
    return { status: r.status, stream: new TextDecoder().decode(value), cacheControl: r.headers.get("cache-control") };
  }
  const text = await r.text();
  return { status: r.status, body: text ? JSON.parse(text) : undefined };
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
/**
 * What may differ: each service's own version, its ids (numbered by first appearance, per service), times, and the
 * wording of zod's issues (the page shows only `error`).
 */
function strip(a, ids) {
  const walk = (v, key) => {
    if (typeof v === "string" && UUID.test(v)) {
      if (!ids.has(v)) ids.set(v, `(id ${ids.size + 1})`);
      return ids.get(v);
    }
    if (key === "version" && typeof v === "string") return "(version)";
    if (key === "createdAt" && typeof v === "string") return "(time)";
    if (key === "issues" && Array.isArray(v)) return "(issues)";
    // found by the first sync, which NCMail starts as soon as an account is added: the Rust service syncs from step 3
    if (key === "supportsAcl") return "(after the first sync)";
    if (Array.isArray(v)) return v.map((x) => walk(x));
    if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, walk(x, k)]));
    return v;
  };
  return walk(a);
}

/** Only whether each server worked: the words of a failure come from different libraries (imapflow and nodemailer). */
const okOnly = (a) => ({ status: a.status, imap: a.body?.imap?.ok, smtp: a.body?.smtp?.ok, caps: a.body?.imap?.capabilities });

const server = (port, password = "test") => ({ host: "127.0.0.1", port, security: "none", username: "u01@example.test", password });
const imap = (password) => server(11143, password), smtp = (password) => server(11025, password);
const account = { name: "Work", senderName: "Uno Uno", email: "u01@example.test", imap: imap(), smtp: smtp() };
const nobody = "00000000-0000-4000-8000-000000000000";

// [path, token] or { method, path, body, save, compare }; `{acct}`, `{first}`, `{alias}` are that service's own ids
const checks = [
  ...["/api/health", "/api/auth/me", "/api/events", "/api/accounts", "/api/prefs"].flatMap((p) => [[p, "none"], [p, "wrong"]]),
  ["/api/health", "ok"],
  ["/api/auth/me", "ok"],
  ["/api/events", "ok"],
  // step 2: preferences
  { path: "/api/prefs" },
  { method: "PATCH", path: "/api/prefs", body: { readReceipts: "never" } },
  { method: "PATCH", path: "/api/prefs", body: { notifyNewMail: false } },
  { method: "PATCH", path: "/api/prefs", body: { readReceipts: "always" } },
  { path: "/api/prefs" },
  // the add-account form
  { path: "/api/mail-presets" },
  { path: "/api/mail-presets/lookup" },
  { path: "/api/mail-presets/lookup?email=nobody" },
  { method: "POST", path: "/api/accounts/test", body: { imap: imap(), smtp: smtp() }, compare: okOnly },
  { method: "POST", path: "/api/accounts/test", body: { imap: imap("wrong"), smtp: smtp() }, compare: okOnly },
  { method: "POST", path: "/api/accounts/test", body: { imap: imap(""), smtp: smtp() } },
  { method: "POST", path: "/api/accounts/test", body: { accountId: "not-an-id", imap: imap(), smtp: smtp() } },
  // accounts and identities
  { path: "/api/accounts" },
  { method: "POST", path: "/api/accounts", body: { ...account, email: "not an address" } },
  { method: "POST", path: "/api/accounts", body: { ...account, imap: { ...imap(), port: 70000 } } },
  { method: "POST", path: "/api/accounts", body: account, save: (b) => ({ acct: b.id, first: b.identities[0].id }) },
  { path: "/api/accounts" },
  { method: "POST", path: "/api/accounts/test", body: { accountId: "{acct}", imap: imap(""), smtp: smtp("") }, compare: okOnly },
  { path: "/api/accounts/{acct}/identities" },
  { method: "POST", path: "/api/accounts/{acct}/identities", body: { name: "Alias", email: "alias@example.test", replyTo: "" }, save: (b) => ({ alias: b.id }) },
  { method: "POST", path: "/api/accounts/{acct}/identities", body: { name: "Again", email: "ALIAS@example.test" } },
  { method: "POST", path: "/api/accounts/{acct}/identities", body: { name: "Bad", email: "alias@example.test", replyTo: "nope" } },
  { method: "POST", path: `/api/accounts/${nobody}/identities`, body: { name: "X", email: "x@example.test" } },
  { method: "PATCH", path: "/api/accounts/{acct}/identities/{alias}", body: { isDefault: true, signatureHtml: '<b onclick="x()">Hi</b><script>a()</script>', signatureText: "Hi" } },
  { method: "PATCH", path: "/api/accounts/{acct}/identities/{alias}", body: { isDefault: false } },
  { method: "PATCH", path: `/api/accounts/{acct}/identities/${nobody}`, body: { name: "X" } },
  { path: "/api/accounts/{acct}/identities" },
  { method: "PATCH", path: "/api/accounts/{acct}", body: { name: "Job", email: "u01+job@example.test", imap: imap(""), smtp: smtp("") } },
  { method: "PATCH", path: "/api/accounts/{acct}", body: { name: "Job", email: "u01+job@example.test", imap: { ...imap(""), host: "localhost" }, smtp: smtp("") } },
  { method: "PATCH", path: `/api/accounts/${nobody}`, body: { name: "Job", email: "u01@example.test", imap: imap(), smtp: smtp() } },
  { method: "DELETE", path: "/api/accounts/{acct}/identities/{alias}" },
  { method: "DELETE", path: "/api/accounts/{acct}/identities/{alias}" },
  { path: "/api/accounts" },
  // the desktop app's Nextcloud address
  { path: "/api/desktop/nextcloud" },
  { method: "PUT", path: "/api/desktop/nextcloud", body: { url: "http://cloud.example.com" } },
  { method: "PUT", path: "/api/desktop/nextcloud", body: { url: "https://me:pw@cloud.example.com" } },
  { method: "DELETE", path: "/api/desktop/nextcloud" },
  // and gone again
  { method: "DELETE", path: "/api/accounts/{acct}" },
  { path: "/api/accounts" },
  { path: "/api/accounts/{acct}/identities" },
];
let failed = 0;
const state = new Map([[node, { ids: new Map(), vars: {} }], [rust, { ids: new Map(), vars: {} }]]);
try {
  for (const c of checks) {
    const { method = "GET", path, body, save, compare = (x) => x, token = "ok" } = Array.isArray(c) ? { path: c[0], token: c[1] } : c;
    const answers = [];
    for (const svc of [node, rust]) {
      const st = state.get(svc);
      const fill = (s) => s.replace(/\{(\w+)\}/g, (_, k) => st.vars[k] ?? `{${k}}`);
      const filled = body === undefined ? undefined : JSON.parse(fill(JSON.stringify(body)));
      const a = await ask(svc, fill(path), token, method, filled);
      if (save && a.status < 300) Object.assign(st.vars, save(a.body));
      answers.push(compare(strip(a, st.ids)));
    }
    const [a, b] = answers;
    const same = isDeepStrictEqual(a, b);
    if (!same) failed++;
    const label = `${method} ${path}${body ? ` ${JSON.stringify(body).slice(0, 70)}` : ""}${token === "ok" ? "" : ` (token: ${token})`}`;
    console.log(`${same ? "same" : "DIFFERENT"}  ${label}${same ? "" : `\n  NCMail: ${JSON.stringify(a)}\n  Rust:   ${JSON.stringify(b)}`}`);
  }
} finally {
  node.child.kill();
  rust.child.kill();
  rmSync(data, { recursive: true, force: true });
}
console.log(failed ? `${failed} of ${checks.length} answers differ` : `all ${checks.length} answers are the same`);
process.exit(failed ? 1 : 0);
