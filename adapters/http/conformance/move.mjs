// The data move of release B, from start to end: Brevduva 0.12's data folder (NCMail's service on its own PostgreSQL,
// made with the bundled programs as the app makes it), filled through NCMail's own API; then the Rust service's first
// start on that folder moves it over (BREVDUVA_PG_BIN), and every answer about the user's data is compared with what
// NCMail answered before. Ids are kept, so they must be the same, not only numbered alike.
//
// Uses the test stack (Dovecot, Mailpit, Radicale) and mailbox u45 (NCMail's own tests use u01–u20, compare.mjs
// u01–u08 and u41/u42), NCMail on port 4193 and a fake Nextcloud on 18603, so it can run beside compare.mjs.
//   cargo build --offline -p brevduva-http && node adapters/http/conformance/move.mjs
// With --app the app opens the folder instead (cargo build --offline -p brevduva; its window shows for a moment).

import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";

const root = join(import.meta.dirname, "..", "..", "..");
const TOKEN = "move-check-token-0123456789abcdefghijklmnopqrstuvwxyz";
const KEY = Buffer.alloc(32, 9).toString("base64");
const BIN = join(root, "resources", "postgres", "bin");
const MBOX = "u45@example.test";
const RADICALE = "http://127.0.0.1:15232";
const need = createRequire(join(root, "ncmail", "apps", "api", "package.json"));
const pg = need("pg");
const { ImapFlow } = need("imapflow");

const data = mkdtempSync(join(tmpdir(), "brevduva-move-"));
const sock = mkdtempSync(join(tmpdir(), "bdm-"));
const children = [];
let failed = 0;
let keep = false;
const cleanup = () => {
  for (const c of children) if (c.exitCode === null) c.kill("SIGINT");
  if (!keep) for (const d of [data, sock]) { try { rmSync(d, { recursive: true, force: true }); } catch { /* still in use */ } }
};
process.on("exit", cleanup);

function run(cmd, args, env = {}) {
  const child = spawn(cmd, args, { env: { ...process.env, ...env }, stdio: ["ignore", "pipe", "pipe"] });
  children.push(child);
  child.log = "";
  child.stdout.on("data", (d) => { child.log += d; });
  child.stderr.on("data", (d) => { child.log += d; });
  child.done = new Promise((r) => child.once("exit", r));
  return child;
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, f, tries = 300) {
  for (let i = 0; i < tries; i++) {
    try { const v = await f(); if (v) return v; } catch { /* not yet */ }
    await sleep(200);
  }
  throw new Error(`${what}: gave up waiting`);
}

// ---- 0.12's data folder: PostgreSQL as src/postgres.ts makes and starts it on macOS and Linux
const init = run(join(BIN, "initdb"), ["-D", join(data, "postgres"), "-U", "ncmail", "-E", "UTF8", "--locale=C", "--no-instructions", "--auth-local=trust", "--auth-host=reject"]);
if (await init.done !== 0) throw new Error(`initdb failed:\n${init.log}`);
const server = run(join(BIN, "postgres"), ["-D", join(data, "postgres"), "-p", "5432", "-c", "listen_addresses=", "-c", `unix_socket_directories=${sock}`, "-c", "max_connections=50", "-c", "logging_collector=off"]);
await until("PostgreSQL", async () => { const c = new pg.Client({ host: sock, user: "ncmail", database: "postgres" }); await c.connect(); await c.query("create database ncmail"); await c.end(); return true; });

// ---- the mailbox: a few messages and a folder of its own
{
  const c = new ImapFlow({ host: "127.0.0.1", port: 11143, secure: false, auth: { user: MBOX, pass: "test" }, logger: false });
  await c.connect();
  try {
    for (const f of await c.list()) if (!f.specialUse && f.path !== "INBOX") await c.mailboxDelete(f.path).catch(() => {});
    for (const f of ["INBOX", "Sent", "Trash", "Drafts", "Archive", "Junk"]) {
      const lock = await c.getMailboxLock(f).catch(() => null);
      if (!lock) continue;
      try { if (c.mailbox.exists) await c.messageDelete("1:*"); } finally { lock.release(); }
    }
    await c.mailboxCreate("Projekt");
    for (const n of [1, 2, 3]) {
      await c.append("INBOX", [`Date: Thu, 0${n} Dec 2026 09:30:00 +0100`, `From: Åsa <asa${n}@example.test>`, `To: ${MBOX}`, `Subject: Flytt ${n}`,
        `Message-ID: <flytt${n}@example.test>`, "", `Body ${n}`, ""].join("\r\n"), n === 1 ? ["\\Seen"] : []);
    }
  } finally { await c.logout(); }
}

// ---- NCMail as Brevduva 0.12 runs it, on that database
const { fakeNextcloud } = await import("./fake-nextcloud.mjs");
const nc = await fakeNextcloud(18603, "dav1", RADICALE);
const ncmail = spawn(process.execPath, ["--no-deprecation", "--import", join(import.meta.dirname, "brevduva-patches.mjs"), "--import", "tsx", "src/server.ts"], {
  cwd: join(root, "ncmail", "apps", "api"), stdio: ["ignore", "pipe", "pipe"],
  env: { ...process.env, DATABASE_URL: `postgresql://ncmail@/ncmail?host=${encodeURIComponent(sock)}`, SECRET_KEY: KEY, API_PORT: "4193", NCMAIL_DESKTOP_TOKEN: TOKEN,
    NEXTCLOUD_URL: "", NCMAIL_OFFLINE_CHANGES: "1" } });
children.push(ncmail);
ncmail.log = "";
ncmail.stdout.on("data", (d) => { ncmail.log += d; });
ncmail.stderr.on("data", (d) => { ncmail.log += d; });
ncmail.done = new Promise((r) => ncmail.once("exit", r));
const NODE = { url: "http://127.0.0.1:4193", header: "x-ncmail-desktop" };
await until("NCMail", async () => (await fetch(`${NODE.url}/api/health`, { headers: { [NODE.header]: TOKEN } })).ok).catch((e) => { throw new Error(`${e.message}\n${ncmail.log}`); });

async function ask(svc, path, method = "GET", body) {
  const headers = { [svc.header]: TOKEN };
  if (body !== undefined) headers["content-type"] = "application/json";
  const r = await fetch(`${svc.url}${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body), signal: AbortSignal.timeout(30000) });
  const text = await r.text();
  return { status: r.status, body: text ? JSON.parse(text) : undefined };
}
async function must(svc, path, method, body) {
  const a = await ask(svc, path, method, body);
  if (a.status >= 300) throw new Error(`${method} ${path}: ${a.status} ${JSON.stringify(a.body)}`);
  return a.body;
}

// ---- the user's data, put in through NCMail
const server12 = { host: "127.0.0.1", port: 11143, security: "none", username: MBOX, password: "test" };
// it sends as uno@example.test, the address the S/MIME key is issued for
const accountBody = { name: "Flytt", senderName: "Uno Flytt", email: "uno@example.test", imap: server12, smtp: { ...server12, port: 11025 } };
const acct = (await must(NODE, "/api/accounts", "POST", accountBody)).id;
const folders = await until("the first sync", async () => {
  const f = (await ask(NODE, `/api/accounts/${acct}/folders`)).body;
  return f?.some((x) => x.path === "Projekt") && f.find((x) => x.specialUse === "\\Inbox")?.total === 3 && f;
});
const inbox = folders.find((x) => x.specialUse === "\\Inbox").id;
const msgs = await until("the messages", async () => { const b = (await ask(NODE, `/api/folders/${inbox}/messages`)).body; return b?.items?.length === 3 && b.items; });
await must(NODE, `/api/accounts/${acct}`, "PATCH", { ...accountBody, name: "Flytt (jobb)", imap: { ...server12, password: undefined }, smtp: { ...server12, port: 11025, password: undefined } });
const alias = (await must(NODE, `/api/accounts/${acct}/identities`, "POST", { name: "Alias", email: "alias@example.test", replyTo: "svar@example.test" })).id;
await must(NODE, `/api/accounts/${acct}/identities/${alias}`, "PATCH", { signatureHtml: "<p>Hälsningar<br>Uno</p>" });
await must(NODE, `/api/accounts/${acct}/labels`, "POST", { name: "Arbete Ö" });
await must(NODE, `/api/accounts/${acct}/saved-searches`, "POST", { name: "Olästa", query: "is:unread" });
await must(NODE, "/api/templates", "POST", { name: "Tack", subject: "Tack!", html: "<p>Tack</p>" });
await must(NODE, "/api/image-senders", "POST", { sender: "news@shop.test" });
await must(NODE, "/api/prefs", "PATCH", { readReceipts: "never", notifyNewMail: false });
await must(NODE, `/api/accounts/${acct}/sieve/connection`, "PUT", { host: "elsewhere.test", port: 14190, security: "none", useImapLogin: false, username: "filter-user", password: "filter-pw" });
const { secureFixtures } = await import("./secure-fixtures.mjs");
const sec = await secureFixtures(root);
const keyFile = (name, v, password) => ({ files: [{ name, contentBase64: sec.vars[v] }], ...(password ? { password } : {}) });
await must(NODE, `/api/accounts/${acct}/keys/import`, "POST", keyFile("bo.asc", "pgpBo"));
await must(NODE, `/api/accounts/${acct}/keys/import`, "POST", keyFile("uno.p12", "p12", "pw"));
const dav = await must(NODE, "/api/dav/accounts", "POST", { url: RADICALE, username: "dav1", password: "test", name: "Radicale" });
const cal = dav.calendars.find((c) => c.name === "Hemma") ?? dav.calendars[0];
if (cal) {
  await must(NODE, `/api/dav/collections/${cal.id}`, "PATCH", { color: "#336699" });
  await must(NODE, `/api/accounts/${acct}/calendar/collection`, "PUT", { collectionId: cal.id, autoImport: true });
}
await must(NODE, "/api/desktop/nextcloud", "PUT", { url: "http://127.0.0.1:18603" });
await must(NODE, "/api/nextcloud/connect-password", "POST", { username: "anna", password: "pasted-pw-1" });
const subject = `Flyttad ${Date.now()}`;
await must(NODE, `/api/accounts/${acct}/send`, "POST", { to: ["bo@example.test"], subject, html: "<p>Skickas efter flytten</p>", sendAt: new Date(Date.now() + 200 * 86400000).toISOString() });
await must(NODE, "/api/messages/bulk", "POST", { action: "snooze", messageIds: [msgs.find((m) => m.subject === "Flytt 3").id], until: new Date(Date.now() + 30 * 86400000).toISOString() });

// ---- what NCMail answers about it
const GETS = ["/api/accounts", `/api/accounts/${acct}/identities`, `/api/accounts/${acct}/labels`, `/api/accounts/${acct}/saved-searches`, "/api/templates",
  "/api/image-senders", "/api/prefs", `/api/accounts/${acct}/keys`, "/api/dav/accounts", `/api/accounts/${acct}/calendar`, "/api/desktop/nextcloud",
  "/api/nextcloud", "/api/outbox", `/api/accounts/${acct}/sieve`];
// folders: which there are and their ids (counts and sync state come back with the sync)
const folderList = (b) => b?.map?.((f) => ({ id: f.id, path: f.path, name: f.name, specialUse: f.specialUse })).sort((a, b) => (a.path < b.path ? -1 : 1));
const before = {};
for (const p of GETS) before[p] = await ask(NODE, p);
before.folders = folderList((await ask(NODE, `/api/accounts/${acct}/folders`)).body);
const db = new pg.Client({ host: sock, user: "ncmail", database: "ncmail" });
await db.connect();
const owners = (await db.query("select distinct owner from accounts")).rows.map((r) => r.owner);
const counts = Object.fromEntries((await db.query(`select 'snoozes' t, count(*)::int n from snoozes union all select 'crypto_keys', count(*)::int from crypto_keys
  union all select 'outbox', count(*)::int from outbox union all select 'dav_collections', count(*)::int from dav_collections`)).rows.map((r) => [r.t, r.n]));
await db.end();
console.log(`seeded: owners ${JSON.stringify(owners)}, ${JSON.stringify(counts)}`);

// ---- 0.12 quits: its service, then its database
ncmail.kill("SIGTERM");
await ncmail.done;
server.kill("SIGINT");
await server.done;

function check(what, ok, detail) {
  console.log(`${ok ? "same" : "DIFFERENT"}  ${what}`);
  if (!ok) { failed++; if (detail) console.log(detail); }
}

// fields only Brevduva's own answers have (1.2: a key's backup, a scheduled mail's retries): left out of the comparison
const NEWER_FIELDS = new Set(["hasBackup", "retry", "attempts"]);
const newer = (a) => JSON.parse(JSON.stringify(a ?? null), (k, v) =>
  (v && typeof v === "object" && !Array.isArray(v) ? Object.fromEntries(Object.entries(v).filter(([f]) => !NEWER_FIELDS.has(f))) : v));

// ---- --app: the app itself opens the folder (a debug build: cargo build --offline -p brevduva), and its page asks
// the same questions through the app's own proxy
if (process.argv.includes("--app")) {
  // a check's data folder uses no keychain: the key as 0.12 keeps it without one
  writeFileSync(join(data, "secret-key"), KEY, { mode: 0o600 });
  const script = join(sock, "move-check.js");
  writeFileSync(script, `(async () => {
  if (window.__moveCheck || location.search) return;
  window.__moveCheck = true;
  const inv = (c, a) => window.__TAURI_INTERNALS__.invoke(c, a || {});
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  for (let t = 0; t < 120000 && !document.querySelector(".header"); t += 200) await sleep(200);
  const out = {};
  for (const p of ${JSON.stringify([...GETS, `/api/accounts/${acct}/folders`])}) {
    const r = await fetch(p);
    const text = await r.text();
    out[p] = { status: r.status, body: text ? JSON.parse(text) : undefined };
  }
  await inv("spike_log", { msg: "answers " + JSON.stringify(out) });
  await inv("spike_log", { msg: "done" });
  await inv("spike_menu", { id: "tray-quit" });
})();`);
  const app = run(join(root, "target", "debug", "brevduva"), [], { BREVDUVA_SPIKE_DATA: data, BREVDUVA_SPIKE_SCRIPT: script });
  const exited = await Promise.race([app.done.then(() => true), sleep(240_000).then(() => false)]);
  const line = app.log.split("\n").find((l) => l.includes("[test main] answers "));
  const answers = line ? JSON.parse(line.slice(line.indexOf("answers ") + 8)) : null;
  console.log(app.log.split("\n").filter((l) => /moved|moving data|not copied|data key/.test(l)).join("\n"));
  check("the app quit by itself", exited && /\[test main\] done/.test(app.log), app.log.split("\n").slice(-40).join("\n"));
  check("postgres/ renamed postgres-before-1.0/", !existsSync(join(data, "postgres")) && existsSync(join(data, "postgres-before-1.0", "PG_VERSION")));
  // contact counts come back with the address books' sync, which the page didn't wait for
  const noCounts = (a) => JSON.parse(JSON.stringify(newer(a)), (k, v) => (k === "contacts" ? "(synced later)" : v));
  for (const p of GETS) check(`GET ${p} (in the app)`, isDeepStrictEqual(noCounts(answers?.[p]), noCounts(before[p])), `  NCMail: ${JSON.stringify(before[p])}\n  app:    ${JSON.stringify(answers?.[p])}`);
  const fa = folderList(answers?.[`/api/accounts/${acct}/folders`]?.body);
  check("the folder list (in the app)", isDeepStrictEqual(fa, before.folders), `  NCMail: ${JSON.stringify(before.folders)}\n  app:    ${JSON.stringify(fa)}`);
  await nc.close();
  if (failed) { keep = true; console.log(`data folder kept: ${data}`); }
  console.log(failed ? `${failed} different` : "all the same");
  process.exit(failed ? 1 : 0);
}

// ---- 1.0's first start on the folder
const rust = run(join(root, "target", "debug", "brevduva-service"), [], {
  BREVDUVA_DATA: data, BREVDUVA_KEY: KEY, BREVDUVA_TOKEN: TOKEN, BREVDUVA_PORT: "0", BREVDUVA_PG_BIN: BIN });
const url = await until("the Rust service", async () => { if (rust.exitCode !== null) throw new Error("stopped"); return rust.log.match(/listening on (http:\/\/\S+)/)?.[1]; }, 600)
  .catch((e) => { throw new Error(`${e.message}\n${rust.log}`); });
const RUST = { url, header: "x-brevduva-desktop" };
console.log(rust.log.split("\n").filter((l) => /moved|not copied/.test(l)).join("\n"));

check("postgres/ renamed postgres-before-1.0/", !existsSync(join(data, "postgres")) && existsSync(join(data, "postgres-before-1.0", "PG_VERSION")));
// contact counts come from the address books' contents, which sync again: waited for
// (synced when something asks for contacts, as after any start that finds them stale)
const SYNCED = new Set(["/api/dav/accounts"]);
await ask(RUST, "/api/contacts?q=a");
for (const p of GETS) {
  const after = SYNCED.has(p) ? await until(p, async () => { const a = await ask(RUST, p); return isDeepStrictEqual(newer(a), before[p]) && a; }, 300).catch(() => ask(RUST, p)) : await ask(RUST, p);
  check(`GET ${p}`, isDeepStrictEqual(newer(after), before[p]), `  NCMail: ${JSON.stringify(before[p])}\n  Rust:   ${JSON.stringify(after)}`);
}
const fa = folderList((await ask(RUST, `/api/accounts/${acct}/folders`)).body);
check("the folder list (ids kept)", isDeepStrictEqual(fa, before.folders), `  NCMail: ${JSON.stringify(before.folders)}\n  Rust:   ${JSON.stringify(fa)}`);
// the sync starts again on the kept folders: the messages come back
const back = await until("the messages after the move", async () => { const b = (await ask(RUST, `/api/folders/${inbox}/messages`)).body; return b?.items?.length === 2 && b.items; }, 300).catch(() => null);
check("the inbox syncs again (two left, one snoozed)", back?.map((m) => m.subject).sort().join() === "Flytt 1,Flytt 2");
// the scheduled mail, sealed by NCMail, is sent by Rust: Mailpit gets it
const ob = (await ask(RUST, "/api/outbox")).body?.[0]?.id;
const sent = ob && await ask(RUST, `/api/outbox/${ob}/send-now`, "POST");
const caught = await until("Mailpit", async () => {
  const r = await (await fetch(`http://127.0.0.1:18025/api/v1/search?query=${encodeURIComponent(`subject:"${subject}"`)}`)).json();
  return r.messages?.length ? r.messages[0] : null;
}, 100).catch(() => null);
check("the scheduled mail is sent after the move", sent?.status < 300 && caught?.Subject === subject, `  send-now: ${JSON.stringify(sent)}`);
// your own S/MIME key moved sealed too: a mail signed with it after the move
const signedSubject = `Signerad efter flytten ${Date.now()}`;
const signed = await ask(RUST, `/api/accounts/${acct}/send`, "POST", { to: ["dave@example.test"], subject: signedSubject, text: "x", security: { sign: true, encrypt: false, protocol: "smime" } });
const signedRaw = await until("Mailpit (signed)", async () => {
  const r = await (await fetch(`http://127.0.0.1:18025/api/v1/search?query=${encodeURIComponent(`subject:"${signedSubject}"`)}`)).json();
  return r.messages?.length ? (await fetch(`http://127.0.0.1:18025/api/v1/message/${r.messages[0].ID}/raw`)).text() : null;
}, 100).catch(() => null);
check("your own key signs after the move", signed.status < 300 && /application\/(x-)?pkcs7-signature/.test(signedRaw ?? ""), `  send: ${JSON.stringify(signed)}`);
// the passwords moved sealed, and open with the same key: the Nextcloud link answers
const st = (await ask(RUST, "/api/nextcloud")).body;
check("the Nextcloud link works after the move", st?.connected === true && st?.valid === true, `  ${JSON.stringify(st)}`);

rust.kill("SIGINT");
await rust.done;
await nc.close();
if (failed) { keep = true; console.log(`data folder kept: ${data}`); }
console.log(failed ? `${failed} different` : "all the same");
process.exit(failed ? 1 : 0);
