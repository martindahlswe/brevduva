// The 500,000-header speed check (docs/rust-tauri-plan.md, "Storage: from PostgreSQL to SQLite"): list and search
// queries on a big Inbox must be at least as fast in 1.0 (the Rust service on SQLite) as in 0.12 (NCMail on PostgreSQL).
// The same mailbox in both, the same requests over HTTP, one after the other on the same machine:
//  - 0.12: a data folder from legacy/seed.mjs (NCMail's own code writes it), NCMail on its PostgreSQL;
//  - 1.0: a copy of that folder opened by the Rust service, which moves it over (settings, account, folders; the mail
//    cache syncs again in 1.0) and then fills the Inbox with the same messages (brevduva-core seed.rs, a bench build).
// The old seed gives each message a conversation of its own, and 1.0 threads them as a sync does (replies by subject),
// so 1.0 goes first and its conversations are written into the old database (by UID) before NCMail runs: both then
// have the same conversations, some of them thousands of messages long.
// No mail server: the seeded account points at a closed port. NCMail on port 4194.
//   node src-tauri/legacy/build.mjs && cargo build --release --offline -p brevduva-http --features bench
//   node adapters/http/conformance/speed.mjs [messages, default 500000]
// BREVDUVA_LEGACY_ROOT: a checkout with ncmail/ and src-tauri/legacy/dist built (default: this one).
// BREVDUVA_PG_BIN: PostgreSQL's programs (default: resources/postgres/bin there).
import { spawn } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

const root = join(import.meta.dirname, "..", "..", "..");
const legacy = process.env.BREVDUVA_LEGACY_ROOT ?? root;
const COUNT = Number(process.argv[2] ?? 500_000);
const TOKEN = "speed-check-token-0123456789abcdefghijklmnopqrstuvwxyz";
const BIN = process.env.BREVDUVA_PG_BIN ?? join(legacy, "resources", "postgres", "bin");
const ROUNDS = 9;
const pg = createRequire(join(legacy, "ncmail", "apps", "api", "package.json"))("pg");

const work = mkdtempSync(join(tmpdir(), "brevduva-speed-"));
const sock = mkdtempSync(join(tmpdir(), "bds-"));
const old = join(work, "old"), moved = join(work, "new");
const children = [];
process.on("exit", () => {
  for (const c of children) if (c.exitCode === null) c.kill("SIGINT");
  for (const d of [work, sock]) { try { rmSync(d, { recursive: true, force: true }); } catch { /* still in use */ } }
});
function run(cmd, args, opts = {}) {
  const child = spawn(cmd, args, { stdio: ["ignore", "pipe", "pipe"], ...opts, env: { ...process.env, ...opts.env } });
  children.push(child);
  child.log = "";
  child.stdout.on("data", (d) => { child.log += d; });
  child.stderr.on("data", (d) => { child.log += d; });
  child.done = new Promise((r) => child.once("exit", r));
  return child;
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, f, tries = 3000) {
  for (let i = 0; i < tries; i++) {
    try { const v = await f(); if (v) return v; } catch { /* not yet */ }
    await sleep(200);
  }
  throw new Error(`${what}: gave up waiting`);
}
const say = (s) => console.log(s);

// ---- 0.12's folder, from the old seed (it starts and stops its own PostgreSQL)
let t = Date.now();
const seed = run(process.execPath, [join(legacy, "src-tauri", "legacy", "dist", "seed.mjs"), old, String(COUNT)], { cwd: legacy });
if (await seed.done !== 0) throw new Error(`seed.mjs failed:\n${seed.log}`);
say(`0.12's folder seeded with ${COUNT} messages in ${((Date.now() - t) / 1000).toFixed(0)} s`);
const KEY = readFileSync(join(old, "secret-key"), "utf8").trim();
cpSync(old, moved, { recursive: true, verbatimSymlinks: true });

// ---- the requests: what the list and the search ask for as you use them
async function suite(svc) {
  const get = async (path) => {
    const r = await fetch(`${svc.url}${path}`, { headers: { [svc.header]: TOKEN }, signal: AbortSignal.timeout(120_000) });
    if (!r.ok) throw new Error(`${path}: ${r.status} ${await r.text()}`);
    return r.json();
  };
  const accounts = await get("/api/accounts");
  const account = accounts[0].id;
  const folders = await get(`/api/accounts/${account}/folders`);
  const inbox = folders.find((f) => f.path === "INBOX").id;
  const list = (q) => `/api/folders/${inbox}/messages?limit=50${q}`;
  // the cursor 40 pages down, as scrolling gets there
  let page = await get(list(""));
  for (let i = 0; i < 39; i++) page = await get(list(`&beforeDate=${encodeURIComponent(page.next.date)}&beforeId=${page.next.id}`));
  const deep = list(`&beforeDate=${encodeURIComponent(page.next.date)}&beforeId=${page.next.id}`);
  let bySender = await get(list("&sort=from"));
  for (let i = 0; i < 9; i++) bySender = await get(list(`&sort=from&cursor=${encodeURIComponent(JSON.stringify({ v: bySender.next.v, id: bySender.next.id }))}`));
  const deepSender = list(`&sort=from&cursor=${encodeURIComponent(JSON.stringify({ v: bySender.next.v, id: bySender.next.id }))}`);
  const search = (q, scope = "") => `/api/accounts/${account}/search?q=${encodeURIComponent(q)}&limit=50${scope}`;
  const requests = [
    ["the folder list", `/api/accounts/${account}/folders`],
    ["Inbox, first page", list("")],
    ["Inbox, 40 pages down", deep],
    ["unread", list("&filter=unread")],
    ["starred", list("&filter=starred")],
    ["with attachments", list("&filter=attachments")],
    ["by sender, first page", list("&sort=from")],
    ["by sender, 10 pages down", deepSender],
    ["by subject", list("&sort=subject")],
    ["by size", list("&sort=size")],
    ["conversations", list("&threads=1")],
    ["search: a word in many (invoice)", search("invoice")],
    ["search: a sender (Pelle)", search("Pelle")],
    ["search: a number (4242)", search("4242")],
    ["search: nothing matches", search("zebrafinch")],
    ["search: from: operator", search("from:anna")],
    ["search: this folder only", search("holiday", `&scope=folder&folderId=${inbox}`)],
  ];
  const out = new Map();
  for (const [name, path] of requests) {
    const times = [];
    let n = 0;
    for (let i = 0; i < ROUNDS + 2; i++) {
      const t0 = performance.now();
      const body = await get(path);
      const ms = performance.now() - t0;
      if (i >= 2) times.push(ms);
      n = (body.items ?? body.hits ?? body.results ?? body).length ?? 0;
    }
    times.sort((a, b) => a - b);
    out.set(name, { ms: times[Math.floor(times.length / 2)], n });
  }
  return out;
}

// ---- 1.0: the Rust service on SQLite, on the copy
t = Date.now();
const rust = run(join(root, "target", "release", "brevduva-service"), [], { env: {
  BREVDUVA_DATA: moved, BREVDUVA_KEY: KEY, BREVDUVA_TOKEN: TOKEN, BREVDUVA_PORT: "0", BREVDUVA_PG_BIN: BIN, BREVDUVA_NO_BACKGROUND: "1",
  BREVDUVA_BENCH_SEED: String(COUNT) } });
const url = await until("the Rust service", async () => /listening on (http:\S+)/.exec(rust.log)?.[1]).catch((e) => { throw new Error(`${e.message}\n${rust.log}`); });
say(`1.0's folder moved and filled in ${((Date.now() - t) / 1000).toFixed(0)} s (${/bench: (.*)/.exec(rust.log)?.[1] ?? "?"})`);
const after = await suite({ url, header: "x-brevduva-desktop" });
rust.kill("SIGINT"); await rust.done;
// 1.0's conversations, for the old database (thread_id there is a bigint from a sequence)
const lite = new DatabaseSync(join(moved, "brevduva.sqlite"), { readOnly: true });
const threads = lite.prepare("select m.uid, m.thread_id from messages m join folders f on f.id = m.folder_id where f.path = 'INBOX' and m.thread_id is not null").all();
lite.close();


// ---- 0.12: NCMail on PostgreSQL
const server = run(join(BIN, "postgres"), ["-D", join(old, "postgres"), "-p", "5432", "-c", "listen_addresses=", "-c", `unix_socket_directories=${sock}`, "-c", "max_connections=50", "-c", "logging_collector=off"]);
await until("PostgreSQL", async () => { const c = new pg.Client({ host: sock, user: "ncmail", database: "ncmail" }); await c.connect(); await c.end(); return true; })
  .catch((e) => { throw new Error(`${e.message}\n${server.log}`); });
const ncmail = run(process.execPath, ["--no-deprecation", "--import", join(import.meta.dirname, "brevduva-patches.mjs"), "--import", "tsx", "src/server.ts"], {
  cwd: join(legacy, "ncmail", "apps", "api"),
  env: { DATABASE_URL: `postgresql://ncmail@/ncmail?host=${encodeURIComponent(sock)}`, SECRET_KEY: KEY, API_PORT: "4194", NCMAIL_DESKTOP_TOKEN: TOKEN, NEXTCLOUD_URL: "" } });
const NODE = { url: "http://127.0.0.1:4194", header: "x-ncmail-desktop" };
await until("NCMail", async () => (await fetch(`${NODE.url}/api/health`, { headers: { [NODE.header]: TOKEN } })).ok).catch((e) => { throw new Error(`${e.message}\n${ncmail.log}`); });
{
  const c = new pg.Client({ host: sock, user: "ncmail", database: "ncmail" });
  await c.connect();
  await c.query("create temp table t (uid bigint primary key, thread bigint)");
  for (let i = 0; i < threads.length; i += 10_000) {
    const part = threads.slice(i, i + 10_000);
    await c.query("insert into t select * from unnest($1::bigint[], $2::bigint[])", [part.map((r) => r.uid), part.map((r) => r.thread_id)]);
  }
  const n = await c.query("update messages m set thread_id = t.thread from t, folders f where f.id = m.folder_id and f.path = 'INBOX' and m.uid = t.uid");
  await c.query("analyze messages");
  await c.end();
  say(`1.0's conversations written into the old database: ${n.rowCount} messages`);
}
await sleep(5000); // its first sync attempts (a closed port) settle
const before = await suite(NODE);
ncmail.kill("SIGINT"); await ncmail.done;
server.kill("SIGINT"); await server.done;

// ---- the verdict: 1.0 no slower, with 2 ms of slack for the timer and the loopback
let slower = 0;
say(`\n${"request".padEnd(34)} ${"0.12 (PostgreSQL)".padStart(18)} ${"1.0 (SQLite)".padStart(14)}   rows`);
for (const [name, a] of before) {
  const b = after.get(name);
  const ok = b.ms <= a.ms + 2;
  if (!ok) slower++;
  say(`${ok ? "ok  " : "SLOW"} ${name.padEnd(29)} ${a.ms.toFixed(1).padStart(15)} ms ${b.ms.toFixed(1).padStart(11)} ms   ${a.n}/${b.n}`);
}
say(slower ? `\n${slower} of ${before.size} slower in 1.0` : `\nall ${before.size} at least as fast in 1.0`);
process.exit(slower ? 1 : 0);
