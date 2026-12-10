// Builds the test data folders for the migration tests (docs/rust-tauri-plan.md, phase 0 step 2: "a data-folder
// corpus"): data folders as Brevduva 0.11 leaves them, each in a known state, made by the app itself. It starts this
// repository's Electron build in a data folder of its own, does what a person would do through the service's API (from
// inside the app's page, as the UI does), and quits the app so the database shuts down cleanly.
//
// Needs NCMail's test servers (pnpm --dir ncmail test:up: Dovecot, Mailpit, Radicale) and a built app (pnpm build).
// Everything lives on those throwaway servers and in the folders made here; nothing touches your own data.
//
//   node scripts/corpus.ts [out dir, default ~/Brevduva-corpus/test] [scenario ...]
//
// Scenarios: empty (first start, no account), basic (one account, some mail), full (everything the migration has to
// carry: see SCENARIOS below). Each goes into <out>/<scenario>-<platform>/Brevduva (development), with a manifest.json
// that says what was made, for the migration tests to check against.
import { spawn, type ChildProcess } from "node:child_process";
import { createServer, type Server } from "node:http";
import net from "node:net";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
// NCMail's own test helpers and fixtures (read only): mail delivered over IMAP, throwaway keys and certificates
import { deliver, imap, resetMailbox, user } from "../ncmail/apps/api/test/helpers.ts";
import { makeCert, makePgp, p12 } from "../ncmail/apps/api/test/secure-fixtures.ts";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const out = resolve(process.argv[2] ?? join(homedir(), "Brevduva-corpus", "test"));
const wanted = process.argv.slice(3);
const NAME = "Brevduva (development)";
const IMAP_PORT = 11143, SMTP_PORT = 11025, SIEVE_PORT = 14190, DAV = "http://127.0.0.1:15232";
const PASSWORD = "test"; // the test servers' password for every user (ncmail/testing)
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const say = (m: string) => console.log(m);

// ---- the app ----

type Call = (path: string, init?: { method?: string; body?: unknown }) => Promise<any>;

/** Start the Electron build in `root`, wait for its page, and hand back an API caller that runs inside that page. */
async function startApp(root: string): Promise<{ call: Call; quit: () => Promise<void> }> {
  const port = 9340;
  const child = spawn(join(repo, "node_modules", ".bin", "electron"), [".", `--remote-debugging-port=${port}`], {
    cwd: repo, stdio: "ignore", env: { ...process.env, BREVDUVA_DATA_ROOT: root },
  });
  let ws: WebSocket | undefined;
  for (let k = 0; k < 600 && !ws; k++) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json() as any[];
      const page = list.find((p) => p.type === "page" && /^http:\/\/127\.0\.0\.1:\d+\//.test(p.url));
      if (page) ws = new WebSocket(page.webSocketDebuggerUrl);
    } catch { /* not up yet */ }
    if (!ws) await sleep(100);
  }
  if (!ws) throw new Error("the app's page did not come up");
  await new Promise((r, j) => { ws!.onopen = r; ws!.onerror = j; });
  let id = 0;
  const pending = new Map<number, (m: any) => void>();
  ws.onmessage = (e) => { const m = JSON.parse(String(e.data)); pending.get(m.id)?.(m); pending.delete(m.id); };
  const evaluate = (expression: string) => new Promise<any>((r) => {
    const n = ++id; pending.set(n, r);
    ws!.send(JSON.stringify({ id: n, method: "Runtime.evaluate", params: { expression, awaitPromise: true, returnByValue: true } }));
  });
  const call: Call = async (path, init = {}) => {
    const method = init.method ?? (init.body !== undefined ? "POST" : "GET");
    const expr = `(async () => { const r = await fetch(${JSON.stringify(`/api${path}`)}, { method: ${JSON.stringify(method)}, ${
      init.body !== undefined ? `headers: { "content-type": "application/json" }, body: ${JSON.stringify(JSON.stringify(init.body))},` : ""
    } }); const t = await r.text(); return JSON.stringify({ status: r.status, text: t }); })()`;
    for (let k = 0; k < 100; k++) { // the service may still be starting
      const r = await evaluate(expr);
      const v = r.result?.result?.value;
      if (typeof v !== "string") { await sleep(200); continue; }
      const { status, text } = JSON.parse(v);
      if (status === 502 || status === 503) { await sleep(200); continue; }
      const data = text ? (() => { try { return JSON.parse(text); } catch { return text; } })() : undefined;
      if (status >= 400) throw new Error(`${method} ${path}: ${status} ${text.slice(0, 300)}`);
      return data;
    }
    throw new Error(`${method} ${path}: no answer`);
  };
  const quit = async () => {
    ws!.close();
    // SIGTERM asks Electron to quit as the menu's Quit does: the service stops, then PostgreSQL shuts down cleanly
    const gone = new Promise<void>((r) => child.once("exit", () => r()));
    child.kill("SIGTERM");
    await Promise.race([gone, sleep(30_000)]);
    if (child.exitCode === null && child.signalCode === null) { child.kill("SIGKILL"); throw new Error("the app did not quit"); }
  };
  return { call, quit };
}

const waitFor = async <T>(f: () => Promise<T | false | null | undefined>, what: string, ms = 60_000): Promise<T> => {
  const until = Date.now() + ms;
  for (;;) {
    const v = await f().catch(() => undefined);
    if (v) return v;
    if (Date.now() > until) throw new Error(`timed out waiting for ${what}`);
    await sleep(500);
  }
};

async function addAccount(call: Call, u: string, name: string, imapPort = IMAP_PORT) {
  const a = await call("/accounts", { body: {
    name, email: u,
    imap: { host: "127.0.0.1", port: imapPort, security: "none", username: u, password: PASSWORD },
    smtp: { host: "127.0.0.1", port: SMTP_PORT, security: "none", username: u, password: PASSWORD },
  } });
  await call(`/accounts/${a.id}/sync`, { method: "POST" });
  const folders = () => call(`/accounts/${a.id}/folders`) as Promise<any[]>;
  await waitFor(async () => { const l = await folders(); return l.some((f) => f.specialUse === "\\Inbox") && !l.some((f) => f.syncing); }, `${u}'s folders`);
  return { id: a.id as string, folders, folder: async (n: string) => (await folders()).find((f) => f.name === n || f.path === n) };
}
const messagesIn = async (call: Call, folderId: string, n: number) => {
  await call(`/folders/${folderId}/sync`, { method: "POST" }).catch(() => {});
  return waitFor(async () => { const l = (await call(`/folders/${folderId}/messages?limit=200`)).items as any[]; return l.length >= n && l; }, `${n} messages`);
};

// ---- stand-ins: a Nextcloud (as NCMail's own tests have it), and a relay to the mail server that can be cut ----

function standInNextcloud(): Promise<{ server: Server; url: string }> {
  const NC = { user: "tester", app: "corpus-app-password" };
  let polls = 0;
  const server = createServer((req, res) => {
    const send = (code: number, b = "", h: Record<string, string> = {}) => res.writeHead(code, h).end(b);
    const json = { "content-type": "application/json" };
    const url = req.url ?? "";
    req.resume();
    req.on("end", () => {
      if (url === "/status.php") return send(200, JSON.stringify({ installed: true, maintenance: false, productname: "Corpus Cloud", version: "34.0.0" }), json);
      if (req.method === "POST" && url === "/index.php/login/v2") return send(200, JSON.stringify({ poll: { token: "tok", endpoint: `http://${req.headers.host}/index.php/login/v2/poll` }, login: `http://${req.headers.host}/login/v2/flow/tok` }), json);
      if (req.method === "POST" && url === "/index.php/login/v2/poll") return ++polls < 2 ? send(404) : send(200, JSON.stringify({ server: `http://${req.headers.host}`, loginName: NC.user, appPassword: NC.app }), json);
      const ok = req.headers.authorization === `Basic ${Buffer.from(`${NC.user}:${NC.app}`).toString("base64")}`;
      if (url.startsWith("/ocs/v2.php/cloud/user")) return ok ? send(200, JSON.stringify({ ocs: { data: { id: NC.user, email: "tester@example.test" } } }), json) : send(401);
      send(ok ? 404 : 401);
    });
  });
  return new Promise((r) => server.listen(0, "127.0.0.1", () => r({ server, url: `http://127.0.0.1:${(server.address() as net.AddressInfo).port}` })));
}

function relay(targetPort: number) {
  const open = new Set<net.Socket>();
  const server = net.createServer((s) => {
    const t = net.connect(targetPort, "127.0.0.1");
    open.add(s); open.add(t); s.pipe(t); t.pipe(s);
    const end = () => { s.destroy(); t.destroy(); open.delete(s); open.delete(t); };
    s.on("error", end); t.on("error", end); s.on("close", end); t.on("close", end);
  });
  return {
    listen: () => new Promise<number>((r) => server.listen(0, "127.0.0.1", () => r((server.address() as net.AddressInfo).port))),
    cut: () => new Promise<void>((r) => { for (const s of open) s.destroy(); open.clear(); server.close(() => r()); }),
  };
}

// ---- the scenarios ----

const day = 86400_000;
const inbox = (n: number) => Array.from({ length: n }, (_, i) => ({
  from: ["Anna Svensson <anna@example.org>", "Erik Lindqvist <erik@example.org>", "Lists <news@lists.example.org>"][i % 3],
  subject: `Message ${i + 1}`, text: `Body of message ${i + 1}`, date: new Date(Date.now() - (n - i) * 3600_000), seen: i % 4 !== 0,
}));

type Manifest = Record<string, unknown>;
const SCENARIOS: Record<string, (call: Call) => Promise<Manifest>> = {
  /** The first start: no account yet. */
  async empty() { return { accounts: 0 }; },

  /** One account with a few messages: the common case. */
  async basic(call) {
    const u = user(43);
    await resetMailbox(u);
    await deliver(u, "INBOX", inbox(12));
    const a = await addAccount(call, u, "Basic");
    await messagesIn(call, (await a.folder("INBOX")).id, 12);
    return { accounts: [{ email: u, inbox: 12 }] };
  },

  /** Everything the migration has to carry over. */
  async full(call) {
    const m: Manifest = {};
    const [A, B, C] = [user(40), user(41), user(42)];
    for (const u of [A, B, C]) await resetMailbox(u);

    // -- account A: mail, folders, a conversation, an attachment, flags
    await imap(A, (c) => c.mailboxCreate("Clients/Acme").then(() => undefined));
    await deliver(A, "INBOX", [
      ...inbox(20),
      { from: "Anna Svensson <anna@example.org>", subject: "Plans", messageId: "<plans-1@example.org>", text: "Shall we?" },
      { from: "Erik Lindqvist <erik@example.org>", subject: "Re: Plans", messageId: "<plans-2@example.org>", inReplyTo: "<plans-1@example.org>", references: ["<plans-1@example.org>"], text: "Yes." },
      { from: "Anna Svensson <anna@example.org>", subject: "Report attached", flagged: true, text: "See the report.", attachments: [{ filename: "report.pdf", content: Buffer.from("%PDF-1.4 corpus"), contentType: "application/pdf" }] },
    ]);
    await deliver(A, "Clients/Acme", [{ from: "Boss <boss@acme.example>", subject: "Contract", text: "Signed." }]);
    const a = await addAccount(call, A, "Work");
    const aInbox = (await a.folder("INBOX")).id;
    let list = await messagesIn(call, aInbox, 23);
    const bySubject = (s: string) => list.find((x: any) => x.subject === s);
    m.accountA = { email: A, inbox: 23, folders: ["Clients/Acme"] };

    // labels, saved searches, sender addresses, templates
    await call(`/accounts/${a.id}/labels`, { body: { name: "Work", color: "#16a34a" } });
    const labels = await call(`/accounts/${a.id}/labels`) as any[];
    await call("/messages/bulk", { body: { action: "label", messageIds: [bySubject("Plans").id], label: labels.find((l) => l.name === "Work")?.slug ?? "work" } });
    await call(`/accounts/${a.id}/saved-searches`, { body: { name: "Unread with files", query: "is:unread has:attachment" } });
    const alt = await call(`/accounts/${a.id}/identities`, { body: { name: "Me (Another)", email: "me@another.test", replyTo: "replies@another.test" } });
    await call("/templates", { body: { name: "Thanks", subject: "Thank you", html: "<p>Thanks for your message.</p>" } });
    m.organising = { labels: ["Work"], savedSearches: 1, identities: ["me@another.test"], templates: ["Thanks"] };

    // snoozed until next week, sent later (tomorrow), a draft, a trusted image sender
    await call("/messages/bulk", { body: { action: "snooze", messageIds: [bySubject("Message 2").id], until: new Date(Date.now() + 7 * day).toISOString() } });
    const later = await call(`/accounts/${a.id}/send`, { body: { to: ["friend@example.org"], subject: "Sent tomorrow", text: "Scheduled.", sendAt: new Date(Date.now() + day).toISOString() } });
    await call(`/accounts/${a.id}/drafts`, { body: { to: ["friend@example.org"], subject: "Half written", text: "Not finished", identityId: alt.id } }).catch((e) => say(`  (draft: ${e.message})`));
    await call("/image-senders", { body: { sender: "anna@example.org" } }).catch((e) => say(`  (image senders: ${e.message})`));
    m.waiting = { snoozed: ["Message 2"], scheduled: later?.scheduled ? ["Sent tomorrow"] : [], drafts: ["Half written"], imageSenders: ["anna@example.org"] };

    // filters and out-of-office, on the server (ManageSieve)
    await call(`/accounts/${a.id}/sieve/connection`, { method: "PUT", body: { host: "", port: SIEVE_PORT, security: "none" } });
    await call(`/accounts/${a.id}/sieve`, { method: "PUT", body: {
      vacation: { enabled: true, subject: "Away", body: "Back on Monday.", days: 7 },
      rules: [{ id: "r1", name: "Acme to its folder", conditions: [{ field: "from", op: "contains", value: "acme.example" }], actions: [{ type: "move", value: "Clients/Acme" }] }],
    } });
    m.sieve = { rules: 1, vacation: true };

    // OpenPGP and S/MIME: a key pair for A, a certificate for the other address
    const pgp = await makePgp(A, "Work");
    const cert = makeCert({ email: "me@another.test", cn: "Me (Another)" });
    await call(`/accounts/${a.id}/keys/import`, { body: { files: [{ name: "work.asc", contentBase64: Buffer.from(pgp.privateArmored).toString("base64") }] } });
    await call(`/accounts/${a.id}/keys/import`, { body: { files: [{ name: "another.p12", contentBase64: Buffer.from(p12(cert, "corpus")).toString("base64") }], password: "corpus" } });
    m.keys = { pgp: [A], smime: ["me@another.test"] };

    // -- account B shares a folder with A
    await deliver(B, "INBOX", inbox(3));
    await imap(B, (c) => c.mailboxCreate("Team").then(() => undefined));
    await deliver(B, "Team", [{ from: "Team <team@example.org>", subject: "Team news", text: "Shared." }]);
    const b = await addAccount(call, B, "Team");
    await call(`/folders/${(await b.folder("Team")).id}/acl`, { method: "PUT", body: { user: A, access: "read" } }).catch((e) => say(`  (sharing: ${e.message})`));
    await call(`/accounts/${a.id}/sync`, { method: "POST" });
    m.accountB = { email: B, shares: { folder: "Team", with: A } };

    // -- calendars and contacts on Radicale (dav1), with an event made in the app
    const davUser = "dav1";
    const davAuth = { authorization: `Basic ${Buffer.from(`${davUser}:${PASSWORD}`).toString("base64")}` };
    await fetch(`${DAV}/${davUser}/corpus-contacts/`, { method: "MKCOL", headers: { ...davAuth, "content-type": "application/xml" },
      body: `<?xml version="1.0"?><d:mkcol xmlns:d="DAV:" xmlns:card="urn:ietf:params:xml:ns:carddav"><d:set><d:prop><d:resourcetype><d:collection/><card:addressbook/></d:resourcetype><d:displayname>Corpus</d:displayname></d:prop></d:set></d:mkcol>` }).catch(() => {});
    await fetch(`${DAV}/${davUser}/corpus-contacts/anna.vcf`, { method: "PUT", headers: { ...davAuth, "content-type": "text/vcard" },
      body: "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:corpus-anna\r\nFN:Anna Svensson\r\nN:Svensson;Anna;;;\r\nEMAIL:anna@example.org\r\nCATEGORIES:Friends\r\nEND:VCARD\r\n" });
    await fetch(`${DAV}/${davUser}/corpus-cal/`, { method: "MKCOL", headers: { ...davAuth, "content-type": "application/xml" },
      body: `<?xml version="1.0"?><d:mkcol xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:set><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>Corpus</d:displayname></d:prop></d:set></d:mkcol>` }).catch(() => {});
    const dav = await call("/dav/accounts", { body: { url: DAV, username: davUser, password: PASSWORD, name: "Radicale" } });
    const cal = await waitFor(async () => ((await call("/calendar/calendars")) as any[]).find((c) => !c.readOnly), "a calendar");
    await call("/calendar/events", { body: { calendarId: cal.id, title: "Planning", start: new Date(Date.now() + 2 * day).toISOString(), end: new Date(Date.now() + 2 * day + 3600_000).toISOString(), location: "Online" } });
    m.dav = { account: dav?.id ? "Radicale" : null, events: ["Planning"], contacts: ["Anna Svensson"] };

    // -- Nextcloud connected (a stand-in that answers the login flow)
    const nc = await standInNextcloud();
    try {
      await call("/desktop/nextcloud", { method: "PUT", body: { url: nc.url } });
      const start = await call("/nextcloud/connect", { method: "POST" });
      await waitFor(async () => (await call("/nextcloud/connect/poll", { body: { id: start.id } })).connected, "the Nextcloud login flow", 20_000);
      m.nextcloud = { connected: true, user: "tester" };
    } finally { nc.server.close(); }

    // -- account C: changes made while its server can't be reached, still waiting to be made there
    await deliver(C, "INBOX", inbox(4));
    const r = relay(IMAP_PORT);
    const c = await addAccount(call, C, "Offline", await r.listen());
    const cList = await messagesIn(call, (await c.folder("INBOX")).id, 4);
    await r.cut();
    await call("/messages/bulk", { body: { action: "read", messageIds: cList.filter((x: any) => !x.seen).map((x: any) => x.id) } });
    await call("/messages/bulk", { body: { action: "star", messageIds: [cList[0].id] } });
    const pending = await call("/pending");
    m.accountC = { email: C, pending };

    await call("/prefs", { method: "PATCH", body: { notifyNewMail: false } }).catch(() => {});
    list = await call(`/folders/${aInbox}/messages?limit=200`).then((x) => x.items);
    m.accountA = { ...(m.accountA as object), afterSnooze: list.length };
    return m;
  },
};

// ---- run ----

const platform = process.platform === "darwin" ? "mac" : process.platform === "win32" ? "windows" : "linux";
const version = JSON.parse(readFileSync(join(repo, "package.json"), "utf8")).version;
mkdirSync(out, { recursive: true });
for (const name of wanted.length ? wanted : Object.keys(SCENARIOS)) {
  const scenario = SCENARIOS[name];
  if (!scenario) throw new Error(`no scenario ${name}`);
  const root = join(out, `${name}-${platform}`);
  rmSync(root, { recursive: true, force: true });
  mkdirSync(root, { recursive: true });
  say(`${name}: building in ${root}`);
  const app = await startApp(root);
  let manifest: Manifest;
  try { manifest = await scenario(app.call); }
  finally { await app.quit(); }
  const data = join(root, NAME);
  const clean = !existsSync(join(data, "postgres", "postmaster.pid"));
  writeFileSync(join(root, "manifest.json"), JSON.stringify({ scenario: name, brevduva: version, platform, made: new Date().toISOString(), shutDownCleanly: clean, ...manifest }, null, 2) + "\n");
  say(`${name}: done${clean ? "" : " (PostgreSQL was not shut down cleanly)"}`);
}
