// Brevduva's routes end to end: the service (adapters/http, brevduva-service: one person, with the app's token) against
// the test stack's real mail and DAV servers, each answer held to Brevduva's reference answer: status, JSON and the
// event stream's start. The reference answers are kept in recorded/answers.json, in the order of the checks below, and
// change only on purpose, when the API does (README.md says how); the keys and signed or encrypted mail of step 10 in
// recorded/test-only-keys-and-mail.json. Step 2's run as one story against the test stack's mail servers (add an account, its
// identities, edit it, remove it); step 3's sync runs against a mailbox seeded here (user u02: folders, messages with
// flags and an attachment), then after changes on the server. Ids and times differ by nature: ids are numbered in the
// order they first appear, and times are left out. Needs the test stack (pnpm test:up, testing/) and a build of the
// service (cargo build -p brevduva-http). Run from the repository:
//   node adapters/http/conformance/compare.mjs
// (SHOW=<part of a check's label> also prints the answers that match.)
import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { fakeNextcloud } from "./fake-nextcloud.mjs";

const root = join(import.meta.dirname, "..", "..", "..");
const TOKEN = "conformance-token-0123456789abcdefghijklmnopqrstuvwxyz";
const KEY = Buffer.alloc(32, 7).toString("base64");
const data = mkdtempSync(join(tmpdir(), "brevduva-conformance-"));
const REFERENCE = join(import.meta.dirname, "recorded", "answers.json");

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

// The test stack's receiving server, as its Authentication-Results name it (the mail to read below): both services believe
// only that server's results, as a user's own server is believed (Brevduva by default only one named as the account's
// mail server, which here is 127.0.0.1)
const AUTHSERV_ID = "mx.example.test";

const rust = await start("brevduva-service", join(process.env.CARGO_TARGET_DIR ? resolve(process.env.CARGO_TARGET_DIR) : join(root, "target"), "debug", "brevduva-service"), [], {
  env: { ...process.env, BREVDUVA_DATA: data, BREVDUVA_KEY: KEY, BREVDUVA_TOKEN: TOKEN, BREVDUVA_PORT: "0", BREVDUVA_MAX_MESSAGE_MB: "3",
    BREVDUVA_SNOOZE_TICK_MS: "1000", BREVDUVA_AUTHSERV_ID: AUTHSERV_ID },
}, (log) => log.match(/listening on (http:\/\/\S+)/)?.[1], "x-brevduva-desktop");

/** One request to a service, with the token (`ok`), another token, or none. */
async function ask(svc, path, token, method = "GET", body, upload) {
  const headers = token === "ok" ? { [svc.header]: TOKEN } : token === "wrong" ? { [svc.header]: TOKEN.slice(0, -1) + "!" } : {};
  if (body !== undefined) headers["content-type"] = "application/json";
  let payload = body === undefined ? undefined : JSON.stringify(body);
  if (upload) {
    payload = new FormData();
    payload.append("file", new Blob([upload.content], { type: upload.type }), upload.name);
  }
  const r = await fetch(`${svc.url}${path}`, { method, headers, body: payload, signal: AbortSignal.timeout(30000) });
  if (r.headers.get("content-type")?.startsWith("text/event-stream")) {
    const reader = r.body.getReader();
    const { value } = await reader.read();
    await reader.cancel();
    return { status: r.status, stream: new TextDecoder().decode(value), cacheControl: r.headers.get("cache-control") };
  }
  const type = r.headers.get("content-type") ?? "";
  if (type && !type.startsWith("application/json")) {
    // a file: its headers and a fingerprint of its bytes
    const bytes = Buffer.from(await r.arrayBuffer());
    const h = (k) => r.headers.get(k);
    return { status: r.status, file: { type, disposition: h("content-disposition"), nosniff: h("x-content-type-options"), csp: h("content-security-policy"),
      size: bytes.length, sha: createHash("sha256").update(bytes).digest("hex").slice(0, 16) } };
  }
  const text = await r.text();
  return { status: r.status, body: text ? JSON.parse(text) : undefined };
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
/**
 * What may differ: each service's own version, its ids (numbered by first appearance, per service), times, and the
 * wording of zod's issues (the page shows only `error`).
 */
const NEW_KEYS = new Set(["revocationUnchecked", "unverified", "invited", "startAt", "endAt", "newer", "toList", "toMore", "isOrganizer", "nc", "route", "via"]);
function strip(a, ids) {
  // a message (it has a uid, or is a page's `next`) or a folder: each has numbers of its own
  let kind = "f";
  const walk = (v, key) => {
    // each service has a Nextcloud of its own (step 11), the same but for its port
    if (typeof v === "string") v = v.replace(/127\.0\.0\.1:1860[12]/g, "(nextcloud)");
    if (typeof v === "string" && UUID.test(v)) {
      if (!ids.has(v)) ids.set(v, `(id ${ids.size + 1})`);
      return ids.get(v);
    }
    if (key === "version" && typeof v === "string") return "(version)";
    if (key === "createdAt" && typeof v === "string") return "(time)";
    // every folder is synced (NOTIFY, extra IDLE), the reference saw only some: whether one was synced yet may differ
    if (key === "lastSyncedAt" && (typeof v === "string" || v === null)) return "(time)";
    if (key === "lastEvent" && typeof v === "string") return "(time)";
    if (key === "sendAt" && typeof v === "string") return "(time)";
    // the background cycle may be syncing at any moment, in either service (the waits below look at the real values)
    if (key === "syncing" || key === "queued") return "(timing)";
    // folder and message ids are numbers each service counts on its own
    if ((key === "id" || key === "folderId" || key === "threadId" || key === "outboxId") && typeof v === "string" && /^\d+$/.test(v)) {
      const k = `${key === "folderId" ? "f" : key === "threadId" ? "t" : key === "outboxId" ? "o" : kind}${v}`;
      if (!ids.has(k)) ids.set(k, `(n ${ids.size + 1})`);
      return ids.get(k);
    }
    if (key === "issues" && Array.isArray(v)) return "(issues)";
    // card and event ids: [collection, name in it, ...] as base64url JSON; names made here are random
    if (typeof v === "string" && /^[A-Za-z0-9_-]{24,}$/.test(v)) {
      try {
        const d = JSON.parse(Buffer.from(v, "base64url").toString("utf8"));
        if (Array.isArray(d) && UUID.test(d[0])) {
          if (!ids.has(v)) ids.set(v, `(obj ${ids.size + 1})`);
          return ids.get(v);
        }
      } catch { /* not one */ }
    }
    if ((key === "etag" || key === "syncedAt") && typeof v === "string") return `(${key})`;
    // a new card or event's UID is random
    if (key === "uid" && typeof v === "string" && UUID.test(v)) return "(uid)";
    // sanitize-html writes empty elements as <img ... />, ammonia as <img ...>: the same HTML
    if ((key === "html" || key === "signatureHtml") && typeof v === "string") return v.replace(/\s*\/>/g, ">");
    // found by the first sync, which both start as soon as an account is added: it may not have run yet
    if (key === "supportsAcl") return "(after the first sync)";
    if (Array.isArray(v)) return v.map((x) => walk(x));
    if (v && typeof v === "object") {
      const outer = kind;
      kind = "uid" in v || "v" in v || ("date" in v && "id" in v) ? "m" : key === undefined || "path" in v ? "f" : kind;
      // in the order of the keys, so ids are numbered the same whatever order each service writes its keys in
      // what Brevduva says that the reference answers never did: whether a valid S/MIME signature's certificate was checked for
      // revocation, and whether a message's sender was confirmed (both 1.3.1); an invitation's people, moments and
      // whether it is a newer version not applied (1.3.2); whether you organize an event (1.3.6, for dragging it)
      // and on the filter page, how filters are reached: directly or through Nextcloud Mail, and what Nextcloud says (1.5.0)
      const keys = Object.entries(v).filter(([k]) => !NEW_KEYS.has(k));
      const out = Object.fromEntries(keys.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([k, x]) => [k, walk(x, k)]));
      kind = outer;
      return out;
    }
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

// step 3: a mailbox of its own for the sync, seeded with imapflow straight on the server
const { ImapFlow } = createRequire(import.meta.url)("imapflow");
const U2 = { host: "127.0.0.1", port: 11143, secure: false, auth: { user: "u02@example.test", pass: "test" }, logger: false };
async function onServer(f) {
  const c = new ImapFlow(U2);
  await c.connect();
  try { return await f(c); } finally { await c.logout(); }
}
const mail = (n) => [
  `Date: Thu, ${String(n).padStart(2, "0")} Dec 2026 09:30:00 +0100`,
  `From: =?utf-8?q?=C3=85sa_Nr${n}?= <asa${n}@example.test>`,
  `To: u02@example.test, Bo <bo@example.test>`,
  n % 2 ? `Cc: Cee <cee@example.test>` : null,
  `Subject: =?utf-8?q?R=C3=A4kning?= ${n}`,
  `Message-ID: <m${n}@example.test>`,
  n > 1 ? `In-Reply-To: <m${n - 1}@example.test>\r\nReferences: <m1@example.test>\r\n <m${n - 1}@example.test>` : null,
  "", `Body ${n}`, "",
].filter((l) => l !== null).join("\r\n");
const attached = [
  "Date: Fri, 04 Dec 2026 10:00:00 +0000", "From: Doc <doc@example.test>", "To: u02@example.test", "Subject: With a file",
  "Message-ID: <att@example.test>", "MIME-Version: 1.0", 'Content-Type: multipart/mixed; boundary="b"', "",
  "--b", "Content-Type: text/plain", "", "See the file.", "--b", 'Content-Type: application/pdf; name="a.pdf"',
  'Content-Disposition: attachment; filename="a.pdf"', "Content-Transfer-Encoding: base64", "", "JVBERi0=", "--b--", "",
].join("\r\n");
await onServer(async (c) => {
  for (const f of await c.list()) if (!f.specialUse && f.path !== "INBOX" && !/^(Shared|Public)\b/.test(f.path)) await c.mailboxDelete(f.path).catch(() => {});
  await c.mailboxDelete("Gammal").catch(() => {});
  for (const f of ["INBOX", "Sent", "Trash", "Junk", "Drafts", "Archive"]) {
    const lock = await c.getMailboxLock(f);
    try { if (c.mailbox.exists) await c.messageDelete("1:*"); } finally { lock.release(); }
  }
  await c.mailboxCreate("Skräp");
  await c.mailboxCreate("Arkiv/2026");
  await c.append("INBOX", mail(1), ["\\Seen"]);
  await c.append("INBOX", mail(2), ["\\Seen", "\\Flagged", "$ncl_work"]);
  await c.append("INBOX", mail(3), []);
  await c.append("INBOX", attached, ["\\Answered"]);
  await c.append("Skräp", mail(5), []);
});
// u03 shares two folders with u02: one readable, one only visible (rights "l"); and u02 gets a folder of old mail,
// big enough (over 500) that the first sync leaves most of it on the server
const U3 = { ...U2, auth: { user: "u03@example.test", pass: "test" } };
{
  const c = new ImapFlow(U3);
  await c.connect();
  try {
    for (const f of ["Team", "Peek"]) await c.mailboxDelete(f).catch(() => {});
    for (const [f, rights] of [["Team", "lrs"], ["Peek", "l"]]) {
      await c.mailboxCreate(f);
      const r = await c.exec("SETACL", [{ type: "STRING", value: f }, { type: "STRING", value: "u02@example.test" }, { type: "STRING", value: rights }]);
      r.next();
    }
    await c.append("Team", mail(7), []);
  } finally { await c.logout(); }
}
const OLD = 510, RECENT = 10;
await onServer(async (c) => {
  await c.mailboxCreate("Gammal");
  // (SEARCH SINCE goes by the date the server got a message, so the old ones are appended with an old one)
  for (let i = 0; i < OLD; i++) {
    const day = 1 + (i % 28);
    await c.append("Gammal", mail(1).replace("Thu, 01 Dec 2026", `Mon, ${String(day).padStart(2, "0")} Jan 2018`).replace("<m1@", `<old${i}@`),
      ["\\Seen"], new Date(Date.UTC(2018, 0, day, 9)));
  }
  for (let i = 0; i < RECENT; i++) await c.append("Gammal", mail(1).replace("<m1@", `<new${i}@`), []);
});
// step 4: mail to read, in a folder of its own ("Läsa")
const crlf = (lines) => lines.join("\r\n");
const rich = crlf([
  "Return-Path: <bounce@news.shop.test>", "Delivered-To: u02@example.test",
  "Authentication-Results: mx.example.test; spf=pass smtp.mailfrom=bounce@news.shop.test; dkim=pass header.d=shop.test; dmarc=pass header.from=shop.test",
  "Date: Sat, 05 Dec 2026 08:00:00 +0000", "From: Shop <news@shop.test>", "To: u02@example.test", "Reply-To: Shop help <help@shop.test>",
  "Subject: Rik", "Message-ID: <rich@shop.test>", "References: <a@shop.test> <b@shop.test>",
  "List-Unsubscribe: <mailto:leave@shop.test?subject=bye>, <https://shop.test/leave>", "List-Post: <mailto:list@shop.test>",
  "Disposition-Notification-To: News <news@shop.test>", "MIME-Version: 1.0", 'Content-Type: multipart/mixed; boundary="m"', "",
  "--m", 'Content-Type: multipart/related; boundary="r"', "",
  "--r", 'Content-Type: multipart/alternative; boundary="a"', "",
  "--a", "Content-Type: text/plain; charset=utf-8", "Content-Transfer-Encoding: 8bit", "", "Hej då, välkommen!", "",
  "--a", "Content-Type: text/html; charset=utf-8", "",
  '<html><head><style>p{color:red}</style></head><body><p style="color: green; position: fixed">Hej <b>då</b></p>',
  '<img src="cid:logo@shop"><a href="https://shop.test/x" onclick="x()">Shop</a><a href="/api/accounts">bad</a>',
  "<script>alert(1)</script></body></html>", "--a--", "",
  "--r", "Content-Type: image/png", "Content-ID: <logo@shop>", "Content-Transfer-Encoding: base64", "", "iVBORw0KGgo=", "--r--", "",
  "--m", 'Content-Type: application/octet-stream; name="kvitto.pdf"', 'Content-Disposition: attachment; filename="kvitto.pdf"',
  "Content-Transfer-Encoding: base64", "", "JVBERi0xLjQK", "",
  "--m", "Content-Type: text/plain; charset=utf-8", "Content-Disposition: attachment; filename*=UTF-8''r%C3%A4kning%20%C3%A5r.txt",
  "Content-Transfer-Encoding: base64", "", Buffer.from("rad 1\nrad 2\n").toString("base64"), "--m--", "",
]);
const lookalike = crlf([
  "Date: Sun, 06 Dec 2026 08:00:00 +0000", 'From: "service@paypal.com" <alert@paypa1.com>', "To: u02@example.test",
  "Subject: Konto", "Message-ID: <look@paypa1.com>", "List-Unsubscribe: <https://paypa1.com/stop>", "MIME-Version: 1.0",
  "Content-Type: text/html; charset=utf-8", "",
  '<div style="background:url(https://paypa1.com/t.png)">Logga in <img src="https://paypa1.com/pixel.gif" width="1"></div>', "",
]);
const forged = crlf([
  "Authentication-Results: mx.example.test; spf=fail smtp.mailfrom=x@bank.test; dkim=none",
  "Date: Mon, 07 Dec 2026 08:00:00 +0000", "From: Bank <info@bank.test>", "To: u02@example.test", "Subject: Faktura",
  "Message-ID: <forged@bank.test>", "", "Betala nu.", "",
]);
const plain = crlf(["Date: Tue, 08 Dec 2026 08:00:00 +0000", "From: Anna Svensson <anna@example.test>", "To: u02@example.test", "Subject: Lunch",
  "Message-ID: <lunch@example.test>", "", "Ses vi?", ""]);
// large (over the 3 MB both services are started with): it opens, and its files download, only part by part
const noise = (n, seed) => { const b = Buffer.alloc(n); let x = seed; for (let i = 0; i < n; i++) { x = (x * 1103515245 + 12345) >>> 0; b[i] = x >>> 24; } return b; };
const b64lines = (buf) => buf.toString("base64").match(/.{1,76}/g);
const large = crlf([
  "Date: Wed, 09 Dec 2026 08:00:00 +0000", "From: Foto <foto@example.test>", "To: u02@example.test", "Subject: Stor",
  "Message-ID: <large@example.test>", "MIME-Version: 1.0", 'Content-Type: multipart/mixed; boundary="m"', "",
  "--m", 'Content-Type: multipart/related; boundary="r"', "",
  "--r", "Content-Type: text/html; charset=utf-8", "Content-Transfer-Encoding: quoted-printable", "",
  '<p>Bilder fr=C3=A5n resan <img src=3D"cid:kart@foto"></p>', "",
  "--r", "Content-Type: image/png", "Content-ID: <kart@foto>", "Content-Transfer-Encoding: base64", "", "iVBORw0KGgo=", "--r--", "",
  "--m", 'Content-Type: application/pdf; name="resa.pdf"', 'Content-Disposition: attachment; filename="resa.pdf"',
  "Content-Transfer-Encoding: base64", "", ...b64lines(noise(1_500_000, 1)), "",
  "--m", 'Content-Type: application/octet-stream; name="bilder.zip"', 'Content-Disposition: attachment; filename="bilder.zip"',
  "Content-Transfer-Encoding: base64", "", ...b64lines(noise(1_500_001, 2)), "",
  "--m", "Content-Type: text/plain; charset=utf-8", 'Content-Disposition: attachment; filename="lista.txt"',
  "Content-Transfer-Encoding: quoted-printable", "", "k=C3=B6p film", "--m--", "",
]);
// step 5: conversations ("Samtal"), by reply headers, by subject only, bridged, and across folders (a reply in Sent)
const msg = ({ date, from, to = "u02@example.test", cc, subject, id, irt, refs }) => crlf([
  `Date: ${date} Nov 2026 10:00:00 +0000`, `From: ${from}`, `To: ${to}`, ...(cc ? [`Cc: ${cc}`] : []), `Subject: ${subject}`,
  `Message-ID: <${id}@example.test>`, ...(irt ? [`In-Reply-To: <${irt}@example.test>`] : []),
  ...(refs ? [`References: ${refs.map((r) => `<${r}@example.test>`).join(" ")}`] : []), "", `Om ${subject}.`, "",
]);
const BO = "Bo <bo@example.test>", ME = "Sync <u02@example.test>";
const talk = [
  [msg({ date: "01", from: BO, subject: "Offert till Bo", id: "a1" }), ["\\Seen"]],
  [msg({ date: "03", from: BO, subject: "Re: Offert till Bo", id: "a3", refs: ["a1", "a2"] }), []],
  [msg({ date: "01", from: ME, to: "Eva <eva@example.test>", subject: "Projektplan våren", id: "s0" }), ["\\Seen"]],
  [msg({ date: "04", from: "Eva <eva@example.test>", cc: BO, subject: "SV: Projektplan våren", id: "s1" }), []],
  [msg({ date: "05", from: "Cia <cia@example.test>", subject: "Lunch på fredag", id: "b1" }), ["\\Seen"]],
  [msg({ date: "06", from: "Dan <dan@example.test>", subject: "Kvartalsrapport", id: "c1" }), ["\\Seen", "\\Flagged"]],
  [msg({ date: "07", from: "Dan <dan@example.test>", subject: "Re: Kvartalsrapport", id: "m1", refs: ["c1", "b1"] }), []],
  [msg({ date: "08", from: "Nyheter <news@example.test>", subject: "Nyhetsbrev vecka 45", id: "n1" }), ["\\Seen"]],
  [msg({ date: "09", from: "Nyheter <news@example.test>", subject: "Nyhetsbrev vecka 45", id: "n2" }), []],
];
await onServer(async (c) => {
  await c.mailboxDelete("Samtal").catch(() => {});
  await c.mailboxCreate("Samtal");
  for (const [m, flags] of talk) await c.append("Samtal", m, flags);
  await c.append("Sent", msg({ date: "02", from: ME, to: BO, subject: "Re: Offert till Bo", id: "a2", irt: "a1", refs: ["a1"] }), ["\\Seen"]);
});
await onServer(async (c) => {
  await c.mailboxDelete("Läsa").catch(() => {});
  await c.mailboxCreate("Läsa");
  for (const m of [rich, lookalike, forged, plain, large]) await c.append("Läsa", m, []);
});
// step 6: read-receipt requests (one for each service, since answering one marks it on the server) and a list to leave by mail
const asking = (who) => crlf([
  "Return-Path: <boss@example.test>", "Date: Mon, 07 Dec 2026 10:00:00 +0000", "From: Boss <boss@example.test>",
  "To: u02@example.test", `Subject: Kvitto ${who}`, `Message-ID: <kvitto-${who}@example.test>`,
  "Disposition-Notification-To: Boss <boss@example.test>", "", "Läs detta.", "",
]);
const listMail = crlf([
  "Date: Mon, 07 Dec 2026 11:00:00 +0000", "From: Lista <list@example.test>", "To: u02@example.test", "Subject: Veckobrev",
  "Message-ID: <lista@example.test>", "List-Unsubscribe: <mailto:leave@example.test?subject=bye>", "", "Nytt i veckan.", "",
]);
await onServer(async (c) => {
  await c.mailboxDelete("Kvitto").catch(() => {});
  await c.mailboxCreate("Kvitto");
  for (const m of [asking("node"), asking("rust"), listMail]) await c.append("Kvitto", m, []);
});
// step 7: a mailbox of its own (u06), reached through a proxy of its own
// that can be cut, so changes made while the mail server can't be reached are queued and sent later
const ch = (date, subject, id) => crlf([`Date: ${date} Jan 2027 10:00:00 +0000`, "From: Bo <bo@example.test>", "To: me@example.test",
  `Subject: ${subject}`, `Message-ID: <${id}@example.test>`, "", `Om ${subject}.`, ""]);
for (const user of ["u06@example.test"]) {
  const c = new ImapFlow({ ...U2, auth: { user, pass: "test" } });
  await c.connect();
  try {
    for (const f of ["Projekt", "Snoozed"]) await c.mailboxDelete(f).catch(() => {});
    for (const f of ["INBOX", "Trash", "Junk"]) {
      const lock = await c.getMailboxLock(f);
      try { await c.messageDelete("1:*").catch(() => {}); } finally { lock.release(); }
    }
    await c.mailboxCreate("Projekt");
    for (const [m, flags] of [[ch("01", "Ett", "e1"), []], [ch("02", "Två", "e2"), ["\\Seen"]], [ch("03", "Tre", "e3"), []], [ch("04", "Fyra", "e4"), ["\\Seen", "\\Flagged"]]]) {
      await c.append("INBOX", m, flags);
    }
  } finally { await c.logout(); }
}
const net = await import("node:net");
// step 9: another mailbox of its own (u08) with no folders of its own, no filters and a
// fresh "Delad" (so it is shared with nobody)
async function sieveReset(user) {
  const sock = net.connect(14190, "127.0.0.1");
  let buf = "";
  sock.on("data", (d) => { buf += d.toString("utf8"); });
  const waitOk = async () => { for (let i = 0; i < 100 && !/^(OK|NO|BYE)\b.*\r\n$/m.test(buf); i++) await new Promise((r) => setTimeout(r, 20)); buf = ""; };
  await waitOk();
  for (const line of [`AUTHENTICATE "PLAIN" "${Buffer.from(`\0${user}\0test`).toString("base64")}"`, 'SETACTIVE ""', 'DELETESCRIPT "ncmail"', "LOGOUT"]) {
    sock.write(`${line}\r\n`);
    await waitOk();
  }
  sock.destroy();
}
for (const user of ["u08@example.test"]) {
  const c = new ImapFlow({ ...U2, auth: { user, pass: "test" } });
  await c.connect();
  try {
    const mine = (await c.list()).filter((f) => !f.specialUse && f.path !== "INBOX" && !/^(Shared|Public)\//.test(f.path));
    for (const f of mine.sort((a, b) => b.path.length - a.path.length)) await c.mailboxDelete(f.path).catch(() => {});
    // what an earlier run left in Trash
    for (const f of (await c.list()).filter((f) => /^Trash\//.test(f.path)).sort((a, b) => b.path.length - a.path.length)) await c.mailboxDelete(f.path).catch(() => {});
    await c.mailboxCreate("Delad");
  } finally { await c.logout(); }
  await sieveReset(user);
}
// step 10: signed and encrypted mail (secure-fixtures.mjs: the kept test keys and messages), in a mailbox of its own
// (u42) whose account sends as uno@example.test, the address the keys are issued for
const { secureFixtures } = await import("./secure-fixtures.mjs");
const sec10 = await secureFixtures();
for (const user of ["u42@example.test"]) {
  const c = new ImapFlow({ ...U2, auth: { user, pass: "test" } });
  await c.connect();
  try {
    for (const f of ["INBOX", "Drafts", "Sent"]) {
      const lock = await c.getMailboxLock(f).catch(() => null);
      if (!lock) continue;
      try { if (c.mailbox.exists) await c.messageDelete("1:*"); } finally { lock.release(); }
    }
    for (const m of sec10.messages) await c.append("INBOX", m, []);
  } finally { await c.logout(); }
}
const acc10 = { name: "Hemlig", senderName: "Uno Uno", email: "uno@example.test",
  imap: { host: "127.0.0.1", port: 11143, security: "none", username: "{mbox10}", password: "test" },
  smtp: { host: "127.0.0.1", port: 11025, security: "none", username: "{mbox10}", password: "test" } };
const keyFile = (name, v) => ({ files: [{ name, contentBase64: sec10.vars[v] }] });
const bySerial = (b) => Object.fromEntries(b.items.map((i) => [i.subject.split(" ")[0].toLowerCase(), i.id]));
/** What Mailpit caught (`n` messages), each opened by the judge: kinds, who can read it, signatures, the words inside. */
async function judged(n) {
  let list = [];
  for (let i = 0; i < 100; i++) {
    list = (await (await fetch(`${MAILPIT}/api/v1/messages`)).json()).messages ?? [];
    if (list.length >= n) break;
    await new Promise((r) => setTimeout(r, 200));
  }
  const out = [];
  for (const m of list.reverse()) out.push(await sec10.judge(Buffer.from(await (await fetch(`${MAILPIT}/api/v1/message/${m.ID}/raw`)).arrayBuffer())));
  return out;
}
const sentOnly = (a) => ({ status: a.status, body: a.body, judged: a.judged });
/** The reader's answer, but for the text of HTML-only mail: the known difference of step 4 (the reference made it with html-to-text). */
const htmlOnly = (a) => ({ ...a, body: a.body?.html ? { ...a.body, text: "(made from the HTML)" } : a.body });

/** A TCP proxy to the IMAP server that can be cut (connections refused, open ones dropped) and joined again. */
function proxy(port) {
  const open = new Set();
  let srv;
  const up = () => new Promise((r) => {
    srv = net.createServer((a) => {
      const b = net.connect(11143, "127.0.0.1");
      open.add(a); open.add(b);
      a.pipe(b); b.pipe(a);
      for (const x of [a, b]) { x.on("error", () => {}); x.on("close", () => { open.delete(x); a.destroy(); b.destroy(); }); }
    });
    srv.listen(port, "127.0.0.1", r);
  });
  const down = () => new Promise((r) => { for (const x of open) x.destroy(); open.clear(); srv.close(() => r()); });
  return { up, down };
}
const proxies = [proxy(11206)];
for (const p of proxies) await p.up();
const acc9 = { name: "Filter", senderName: "Filter", email: "{mbox9}",
  imap: { host: "127.0.0.1", port: 11143, security: "none", username: "{mbox9}", password: "test" },
  smtp: { host: "127.0.0.1", port: 11025, security: "none", username: "{mbox9}", password: "test" } };
/** The mailbox's own address differs (u07, u08): the same answer otherwise. */
const me9 = (a) => JSON.parse(JSON.stringify(a).replace(/u0[78]@example\.test/g, "(me)"));
const rules9 = {
  vacation: { enabled: true, subject: "Borta \"en\" vecka", body: "Hej!\nJag är borta.\n.\nMvh", days: 3, from: "2027-01-01", to: "2027-01-08" },
  rules: [
    { id: "r1", name: "Nyhetsbrev", match: "any", conditions: [{ field: "list-id", op: "contains", value: "news" }, { field: "from", op: "starts-with", value: "nyhet*?" }],
      actions: [{ type: "move", value: "Arkivet/2026" }, { type: "read" }, { type: "label", value: "arbete" }] },
    { id: "r2", name: "Stort\nnamn", conditions: [{ field: "size", op: "over", value: "12" }], actions: [{ type: "star" }, { type: "forward", value: "bo@example.test" }, { type: "stop" }] },
    { id: "r3", enabled: false, conditions: [{ field: "subject", op: "is", value: "x" }], actions: [{ type: "discard" }] },
    { id: "r4", conditions: [{ field: "to", op: "not-contains", value: "me" }, { field: "cc", op: "ends-with", value: "@x.test" }], actions: [{ type: "discard" }, { type: "label", value: "BAD label" }] },
    { id: "r5", conditions: [{ field: "subject", op: "is", value: "y" }], actions: [{ type: "forward", value: "not an address" }, { type: "label", value: "ok-1" }] },
  ],
};
const ch1 = { name: "Ändra", senderName: "Ändra", email: "{mbox}",
  imap: { host: "127.0.0.1", port: "{pport}", security: "none", username: "{mbox}", password: "test" },
  smtp: { host: "127.0.0.1", port: 11025, security: "none", username: "{mbox}", password: "test" } };
/** A list's messages by subject (`<prefix><subject>`: id). */
const bySubject = (prefix) => (b) => Object.fromEntries(b.items.map((i) => [`${prefix}${i.subject.toLowerCase().replace("å", "a")}`, i.id]));
/** A message waiting for an offline move has a placeholder UID of its own row (minus its id). */
const waiting = (a) => ({ ...a, body: a.body && { ...a.body, items: a.body.items?.map((i) => ({ ...i, uid: Number(i.uid) < 0 ? "(waiting)" : i.uid })) } });

// step 8: a calendar and an address book on the test stack's Radicale (dav2),
// the same in both
const RADICALE = "http://127.0.0.1:15232";
async function radicale(user, path, method, body, headers = {}) {
  const r = await fetch(`${RADICALE}/${user}/${path}`, { method, body, headers: { authorization: `Basic ${Buffer.from(`${user}:test`).toString("base64")}`, ...headers } });
  return r.status;
}
const vcf = (lines) => ["BEGIN:VCARD", ...lines, "END:VCARD", ""].join("\r\n");
const CARDS = {
  "asa.vcf": vcf(["VERSION:3.0", "UID:asa", "FN:Åsa Berg", "N:Berg;Åsa;;;", "ORG:Acme;Sälj", "EMAIL;TYPE=INTERNET,WORK,pref:asa@example.test", "item1.EMAIL;TYPE=INTERNET:asa@hem.test",
    "item1.X-ABLabel:Stugan", "TEL;TYPE=CELL:070-111", "CATEGORIES:Styrelse,Vänner", "BDAY:1980-02-03", "NOTE:Rad ett\\nrad två", "X-CUSTOM:behåll"]),
  "bo.vcf": vcf(["VERSION:4.0", "UID:bo", "FN:Bo Ek", "EMAIL:bo@example.test", "ADR;TYPE=home:;;Gatan 1;Ort;;123 45;Sverige", "CATEGORIES:Vänner"]),
  "inga.vcf": vcf(["VERSION:3.0", "UID:inga", "FN:Inga Adress", "TEL:08-1"]),
  "team.vcf": vcf(["VERSION:3.0", "UID:team", "FN:Teamet", "N:Teamet;;;;", "X-ADDRESSBOOKSERVER-KIND:group", "X-ADDRESSBOOKSERVER-MEMBER:urn:uuid:asa", "X-ADDRESSBOOKSERVER-MEMBER:urn:uuid:nobody"]),
};
const STHLM = ["BEGIN:VTIMEZONE", "TZID:Europe/Stockholm", "BEGIN:DAYLIGHT", "TZOFFSETFROM:+0100", "TZOFFSETTO:+0200", "DTSTART:19700329T020000", "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU",
  "END:DAYLIGHT", "BEGIN:STANDARD", "TZOFFSETFROM:+0200", "TZOFFSETTO:+0100", "DTSTART:19701025T030000", "RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU", "END:STANDARD", "END:VTIMEZONE"];
const ics = (lines) => ["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//Test//Test//EN", ...lines, "END:VCALENDAR", ""].join("\r\n");
const EVENTS = {
  "lunch.ics": ics([...STHLM, "BEGIN:VEVENT", "UID:lunch", "SUMMARY:Lunch med Åsa", "LOCATION:Kafét", "DESCRIPTION:Rad ett\\nrad två", "DTSTART;TZID=Europe/Stockholm:20300110T120000",
    "DTEND;TZID=Europe/Stockholm:20300110T130000", "STATUS:confirmed", "BEGIN:VALARM", "ACTION:DISPLAY", "TRIGGER:-PT15M", "END:VALARM", "END:VEVENT"]),
  "standup.ics": ics([...STHLM, "BEGIN:VEVENT", "UID:standup", "SUMMARY:Standup", "DTSTART;TZID=Europe/Stockholm:20300107T090000", "DURATION:PT15M",
    "RRULE:FREQ=WEEKLY;BYDAY=MO,WE;UNTIL=20300301T000000Z", "EXDATE;TZID=Europe/Stockholm:20300109T090000", "END:VEVENT",
    "BEGIN:VEVENT", "UID:standup", "RECURRENCE-ID;TZID=Europe/Stockholm:20300114T090000", "SUMMARY:Standup (flyttad)", "DTSTART;TZID=Europe/Stockholm:20300114T100000",
    "DTEND;TZID=Europe/Stockholm:20300114T101500", "END:VEVENT"]),
  "invite.ics": ics(["BEGIN:VEVENT", "UID:invite", "SUMMARY:Styrelsemöte", "DTSTART:20300120T150000Z", "DTEND:20300120T160000Z", "ORGANIZER;CN=Bo Ek:mailto:bo@example.test",
    "ATTENDEE;CN=Bo Ek;PARTSTAT=ACCEPTED:mailto:bo@example.test", "ATTENDEE;CN=Två;RSVP=TRUE;PARTSTAT=NEEDS-ACTION:mailto:U02@example.test", "END:VEVENT"]),
  "daily.ics": ics(["BEGIN:VEVENT", "UID:daily", "SUMMARY:Promenad", "DTSTART:20291220T070000Z", "DTEND:20291220T073000Z", "RRULE:FREQ=DAILY", "END:VEVENT"]),
  "broken.ics": ics(["BEGIN:VEVENT", "UID:broken", "SUMMARY:Trasig", "DTSTART:2030XXXX", "END:VEVENT"]),
};
for (const user of ["dav2"]) {
  // every collection of the user, those an earlier run added (a task list, say) too
  const listed = await fetch(`${RADICALE}/${user}/`, { method: "PROPFIND", headers: { depth: "1", authorization: `Basic ${Buffer.from(`${user}:test`).toString("base64")}` } });
  const own = [...(await listed.text()).matchAll(new RegExp(`<href>/${user}/([^<]+/)</href>`, "g"))].map((m) => m[1]);
  for (const c of new Set(["work/", "contacts/", "home/", ...own])) await radicale(user, c, "DELETE");
  await radicale(user, "work/", "MKCALENDAR", `<?xml version="1.0"?><c:mkcalendar xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:ic="http://apple.com/ns/ical/"><d:set><d:prop><d:displayname>Jobb</d:displayname><ic:calendar-color>#2E9E6AFF</ic:calendar-color></d:prop></d:set></c:mkcalendar>`);
  await radicale(user, "home/", "MKCALENDAR", `<?xml version="1.0"?><c:mkcalendar xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:set><d:prop><d:displayname>Hemma</d:displayname></d:prop></d:set></c:mkcalendar>`);
  await radicale(user, "contacts/", "MKCOL", `<?xml version="1.0"?><d:mkcol xmlns:d="DAV:" xmlns:card="urn:ietf:params:xml:ns:carddav"><d:set><d:prop><d:resourcetype><d:collection/><card:addressbook/></d:resourcetype><d:displayname>Folk</d:displayname></d:prop></d:set></d:mkcol>`);
  for (const [name, card] of Object.entries(CARDS)) await radicale(user, `contacts/${name}`, "PUT", card, { "content-type": "text/vcard" });
  for (const [name, ev] of Object.entries(EVENTS)) await radicale(user, `work/${name}`, "PUT", ev, { "content-type": "text/calendar" });
  await radicale(user, "home/semester.ics", "PUT", ics(["BEGIN:VEVENT", "UID:semester", "SUMMARY:Semester", "DTSTART;VALUE=DATE:20300114", "DTEND;VALUE=DATE:20300119", "END:VEVENT"]), { "content-type": "text/calendar" });
}
// step 11: a Nextcloud (fake-nextcloud.mjs), its calendars and contacts those of the Radicale user
const ncs = [await fakeNextcloud(18602, "dav2", RADICALE)];
const ncOf = () => ncs[0];
// step 8: invitations by mail ("Inbjudan"), older than the two weeks that are added by themselves, so the checks add them
// (a day before this run, to the second: the date of the newest invitation, and so of what lists it)
const DAY_AGO = new Date(Math.floor((Date.now() - 86_400_000) / 1000) * 1000).toISOString();
const AUTH_BO = "Authentication-Results: mx.example.test; spf=pass smtp.mailfrom=bo@example.test; dkim=pass header.d=example.test; dmarc=pass header.from=example.test";
const invite = ({ subject, id, method, seq, extra = [], uid = "planering-2030", date = "Tue, 10 Nov 2026 09:00:00 +0000" }) => crlf([
  AUTH_BO, `Date: ${date}`, "From: Bo Ek <bo@example.test>", "To: u02@example.test", `Subject: ${subject}`,
  `Message-ID: <${id}@example.test>`, "MIME-Version: 1.0", 'Content-Type: multipart/alternative; boundary="a"', "",
  "--a", "Content-Type: text/plain; charset=utf-8", "", `${subject}.`, "",
  "--a", `Content-Type: text/calendar; charset=utf-8; method=${method}`, "", ...ics([`METHOD:${method}`, "BEGIN:VEVENT", `UID:${uid}`,
    `SEQUENCE:${seq}`, "SUMMARY:Planeringsdag", "DTSTART:20300125T090000Z", "DTEND:20300125T150000Z", "LOCATION:Rum 3", "DESCRIPTION:Länk: https://meet.example.test/x",
    "ORGANIZER;CN=Bo Ek:mailto:bo@example.test", "ATTENDEE;CN=Bo Ek;PARTSTAT=ACCEPTED:mailto:bo@example.test",
    "ATTENDEE;CN=Två;RSVP=TRUE;PARTSTAT=NEEDS-ACTION:mailto:u02@example.test", ...extra, "END:VEVENT"]).split("\r\n"), "--a--", "",
]);
const vcsMail = crlf([
  "Date: Wed, 11 Nov 2026 09:00:00 +0000", "From: Cia <cia@example.test>", "To: u02@example.test", "Subject: Gammal kalender", "Message-ID: <vcs@example.test>",
  "MIME-Version: 1.0", 'Content-Type: multipart/mixed; boundary="m"', "", "--m", "Content-Type: text/plain", "", "Se bilagan.", "",
  "--m", 'Content-Type: text/x-vcalendar; name="mote.vcs"', 'Content-Disposition: attachment; filename="mote.vcs"', "",
  "BEGIN:VCALENDAR", "VERSION:1.0", "BEGIN:VEVENT", "UID:vcs-1", "SUMMARY;ENCODING=QUOTED-PRINTABLE;CHARSET=UTF-8:M=C3=B6te i stugan", "DTSTART:20300127T100000Z",
  "DTEND:20300127T110000Z", "ORGANIZER:MAILTO:cia@example.test", "ATTENDEE;ROLE=ATTENDEE;STATUS=NEEDS ACTION;RSVP=YES:u02@example.test", "END:VEVENT", "END:VCALENDAR", "",
  "--m--", "",
]);
const TNEF = "eJ8+IgEAAQiABwAeAAAASVBNLk1pY3Jvc29mdCBTY2hlZHVsZS5NdGdSZXEAlQoBBIABAAUAAADEbW5lAAQCAQOQBgAcAQAABwAAAB4AGgABAAAAHQAAAElQTS5TY2hlZHVsZS5NZWV0aW5nLlJlcXVlc3QAAAAAQABrgwIgBgAAAAAAwAAAAAAAAEYAAAAADYIAAACorc5KG90BQABZggIgBgAAAAAAwAAAAAAAAEYAAAAADoIAAAAQcjBTG90BAgHlg5Da2G4LRRsQmNoAqgA/EwUAAAAAIwAAAAEAAAAwAAAABAAAAIIA4AB0xbcQGoLgCAfqDAEAAAAAAAAAAAAAAAAAAAAAAAAAEAAAAAEjRWeJAwAlgAIgBgAAAAAAwAAAAAAAAEYAAAAAAYIAAAEAAAAfADcAAQAAABAAAABTAHUAYgBqAGUAYwB0AAAAHwAAEAEAAAAGAAAAIAAgAAAAAACJKg==";
const tnefMail = crlf([
  "Date: Thu, 12 Nov 2026 09:00:00 +0000", "From: Org Anizer <org@example.org>", "To: u02@example.test", "Subject: Outlook", "Message-ID: <tnef@example.test>",
  "MIME-Version: 1.0", 'Content-Type: multipart/mixed; boundary="m"', "", "--m", "Content-Type: text/plain", "", "Möte.", "",
  "--m", 'Content-Type: application/ms-tnef; name="winmail.dat"', 'Content-Disposition: attachment; filename="winmail.dat"', "Content-Transfer-Encoding: base64", "",
  ...b64lines(Buffer.from(TNEF, "base64")), "--m--", "",
]);
await onServer(async (c) => {
  await c.mailboxDelete("Inbjudan").catch(() => {});
  await c.mailboxCreate("Inbjudan");
  for (const m of [invite({ subject: "Inbjudan", id: "inv-req", method: "REQUEST", seq: 0 }), invite({ subject: "Ändrad", id: "inv-upd", method: "REQUEST", seq: 1, extra: ["COMMENT:nu kl 10"] }),
    invite({ subject: "Inställd", id: "inv-cancel", method: "CANCEL", seq: 2 }), vcsMail, tnefMail, plain,
    // new mail: added by itself
    invite({ subject: "Ny inbjudan", id: "inv-new", method: "REQUEST", seq: 0, uid: "ny-2030", date: new Date(DAY_AGO).toUTCString() })]) await c.append("Inbjudan", m, []);
});
/** Events that start at the same time come in the order the database keeps them, which neither service defines (their ids,
 * numbered in the order they came, are left out). */
const tiesByUid = (a) => ({ ...a, body: a.body?.events ? { ...a.body, events: [...a.body.events].map((e) => ({ ...e, id: "(event)" })).sort((x, y) => x.start.localeCompare(y.start) || x.uid.localeCompare(y.uid)) } : a.body });
const davAccount = { url: RADICALE, username: "{davuser}", password: "test", name: "Radicale" };
/** The Radicale user (dav1, dav2) is each service's own. */
const davUser = (a) => JSON.parse(JSON.stringify(a).replace(/dav[12]/g, "(user)"));

const u2 = { ...account, name: "Sync", email: "u02@example.test", imap: { ...imap(), username: "u02@example.test" }, smtp: { ...smtp(), username: "u02@example.test" } };
/** Until the account's Inbox has been synced (and nothing is syncing). */
const synced = (b) => Array.isArray(b) && b.some((f) => f.specialUse === "\\Inbox" && f.lastSyncedAt) && !b.some((f) => f.syncing);
/** Until the Inbox lists `n` messages. */
const listing = (n) => (b) => Array.isArray(b?.items) && b.items.length === n;

const MAILPIT = "http://127.0.0.1:18025";
/** The `n` messages Mailpit caught (waiting up to 20 seconds for them), as it parsed them: no ids, times or boundaries. */
async function caught(n) {
  let list = [];
  for (let i = 0; i < 100; i++) {
    list = (await (await fetch(`${MAILPIT}/api/v1/messages`)).json()).messages ?? [];
    if (list.length >= n) break;
    await new Promise((r) => setTimeout(r, 200));
  }
  const out = [];
  for (const s of list.reverse()) {
    const m = await (await fetch(`${MAILPIT}/api/v1/message/${s.ID}`)).json();
    const h = await (await fetch(`${MAILPIT}/api/v1/message/${s.ID}/headers`)).json();
    const head = (k) => h[k]?.map((v) => v.replace(/\s+/g, " ").trim());
    const files = (l) => (l ?? []).map((a) => ({ name: a.FileName, type: a.ContentType, size: a.Size, cid: a.ContentID || undefined }));
    out.push({
      from: m.From, to: m.To, cc: m.Cc, bcc: m.Bcc, replyTo: m.ReplyTo, subject: m.Subject,
      // the plain-text version, words only (html-to-text and mail-parser break lines differently)
      text: (m.Text ?? "").replace(/\s+/g, " ").trim(),
      html: m.HTML || undefined, attachments: files(m.Attachments), inline: files(m.Inline),
      inReplyTo: head("In-Reply-To"), references: head("References"), receiptTo: head("Disposition-Notification-To"),
      contentType: (head("Content-Type")?.[0] ?? "").split(";")[0],
    });
  }
  return out;
}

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
  // step 3: the mirror
  { method: "POST", path: "/api/accounts", body: u2, save: (b) => ({ u2: b.id }) },
  { path: "/api/accounts/{u2}/folders", until: synced, save: (b) => ({ inbox: b.find((f) => f.specialUse === "\\Inbox").id, skrap: b.find((f) => f.path === "Skräp").id,
    team: b.find((f) => f.path === "Shared/u03/Team")?.id, gammal: b.find((f) => f.path === "Gammal").id }) },
  { path: "/api/folders/{inbox}" },
  { path: "/api/folders/999999999" },
  { path: "/api/folders/{inbox}/messages" },
  { path: "/api/folders/{inbox}/messages?threads=1" },
  ...["date_asc", "from", "subject", "size"].map((s) => ({ path: `/api/folders/{inbox}/messages?sort=${s}` })),
  ...["unread", "starred", "attachments"].map((f) => ({ path: `/api/folders/{inbox}/messages?filter=${f}` })),
  { path: "/api/folders/{inbox}/messages?unread=1" },
  { path: "/api/folders/{inbox}/messages?limit=2", save: (b) => ({ cursor: encodeURIComponent(JSON.stringify(b.next)) }) },
  { path: "/api/folders/{inbox}/messages?limit=2&cursor={cursor}" },
  { path: "/api/folders/{inbox}/messages?sort=size&limit=1", save: (b) => ({ sizeCursor: encodeURIComponent(JSON.stringify(b.next)) }) },
  { path: "/api/folders/{inbox}/messages?sort=size&limit=1&cursor={sizeCursor}" },
  { path: "/api/folders/{inbox}/messages?cursor=nonsense" },
  { path: '/api/folders/{inbox}/messages?cursor={"v":"x","id":"1"}', known: "the reference fails (500) on a cursor whose date isn't one; Brevduva says it's invalid (400)" },
  { path: "/api/folders/{skrap}/messages" },
  { method: "POST", path: "/api/folders/{inbox}/sync?ifStale=1" },
  { path: "/api/accounts/{u2}/sync-window" },
  { method: "PUT", path: "/api/accounts/{u2}/sync-window", body: { months: 6 } },
  { method: "PUT", path: "/api/accounts/{u2}/sync-window", body: { months: 700 } },
  { path: "/api/accounts/{u2}/sync-window" },
  // changes on the server: one read, one gone, one new, a folder renamed
  { run: () => onServer(async (c) => {
    const lock = await c.getMailboxLock("INBOX");
    try {
      await c.messageFlagsAdd({ header: { "message-id": "<m3@example.test>" } }, ["\\Seen"]);
      await c.messageDelete({ header: { "message-id": "<m1@example.test>" } });
    } finally { lock.release(); }
    await c.append("INBOX", mail(9), []);
    await c.mailboxRename("Arkiv/2026", "Arkiv/Gammalt");
  }) },
  { method: "POST", path: "/api/accounts/{u2}/sync" },
  // still four, so wait for the changes themselves: the new one there, the one read seen
  { path: "/api/folders/{inbox}/messages", until: (b) => listing(4)(b) && b.items.some((i) => i.subject === "Räkning 9")
    && b.items.some((i) => i.subject === "Räkning 3" && i.seen) },
  { path: "/api/accounts/{u2}/folders", until: (b) => synced(b) && b.some((f) => f.path === "Arkiv/Gammalt") },
  { method: "POST", path: "/api/folders/{skrap}/sync" },
  { path: "/api/folders/{skrap}", until: (b) => !!b?.lastSyncedAt && !b.syncing },
  { path: "/api/folders/{skrap}/messages" },
  // someone else's folders: rights, and mail only where you may read
  { method: "POST", path: "/api/folders/{team}/sync" },
  { path: "/api/folders/{team}", until: (b) => !!b?.lastSyncedAt && !b.syncing },
  { path: "/api/folders/{team}/messages" },
  // Peek (rights "l": visible, not readable) is left out: the server refuses its counts and nothing of it is mirrored
  { path: "/api/accounts/{u2}/folders", compare: (a) => ({ status: a.status, shared: a.body?.filter((f) => f.namespace !== "personal").map((f) => [f.path, f.rights, f.total]) }) },
  // new mail announced over IDLE, with no sync asked for
  { path: "/api/idle", until: (b) => Array.isArray(b) && b.length === 1 && b[0].state === "idle" },
  { run: () => onServer((c) => c.append("INBOX", mail(11), [])) },
  { path: "/api/folders/{inbox}/messages", until: listing(5) },
  { path: "/api/accounts/{u2}/folders", until: (b) => synced(b) && b.find((f) => f.specialUse === "\\Inbox")?.total === 5 },
  // older mail: the first sync of a big folder leaves what's older than the window on the server
  { method: "POST", path: "/api/folders/{gammal}/sync" },
  { path: "/api/folders/{gammal}", until: (b) => !!b?.lastSyncedAt && !b.syncing },
  { path: "/api/folders/{gammal}/messages?limit=300", compare: (a) => ({ status: a.status, count: a.body?.items?.length }) },
  { path: "/api/accounts/{u2}/sync-window" },
  // step 5: a search also finds older mail still on the server, in the background (the newest 40 of a folder)
  { path: "/api/accounts/{u2}/search?q=from:asa1%20before:2018-01-05", compare: (a) => ({ status: a.status }) },
  { path: "/api/accounts/{u2}/search?q=from:asa1%20before:2018-01-05", until: (b) => b && b.pulling === false },
  { path: "/api/folders/{gammal}" },
  { method: "POST", path: "/api/folders/{gammal}/sync-older", body: { count: 7 } },
  { path: "/api/folders/{gammal}" },
  { method: "POST", path: "/api/folders/{gammal}/sync-older", body: { count: "all" } },
  { path: "/api/folders/{gammal}" },
  { path: "/api/accounts/{u2}/sync-window" },
  { method: "POST", path: "/api/folders/{gammal}/sync-older", body: {} },
  { path: "/api/sync/status", compare: (a) => ({ status: a.status, limit: a.body?.limit, running: a.body?.running, waiting: a.body?.waiting }) },
  // step 4: reading
  { path: "/api/accounts/{u2}/folders", save: (b) => ({ lasa: b.find((f) => f.path === "Läsa").id }), compare: (a) => ({ status: a.status }) },
  { method: "POST", path: "/api/folders/{lasa}/sync" },
  { path: "/api/folders/{lasa}", until: (b) => b?.total === 5 && !!b?.lastSyncedAt && !b.syncing },
  { path: "/api/folders/{lasa}/messages", until: listing(5), save: (b) => Object.fromEntries(b.items.map((i) => [i.subject.toLowerCase(), i.id])) },
  { path: "/api/messages/{rik}" },
  { path: "/api/messages/{konto}", compare: (a) => ({ ...a, body: a.body && { ...a.body, text: "(from the HTML)" } }) },
  { path: "/api/messages/{konto}", compare: (a) => ({ status: a.status, text: a.body?.text }),
    known: "the text of HTML-only mail (used only where HTML isn't): the reference's html-to-text listed image addresses and wrapped lines, mail-parser doesn't" },
  { path: "/api/messages/{faktura}" },
  { path: "/api/messages/{lunch}" },
  { path: "/api/messages/999999999" },
  { path: "/api/messages/abc", known: "the reference fails (500) on an id that isn't a number; Brevduva says it isn't found (404)" },
  { path: "/api/messages/{rik}/source" },
  { path: "/api/messages/{rik}/source?download=1" },
  { path: "/api/messages/{rik}/attachments/1" },
  { path: "/api/messages/{rik}/attachments/1?inline=1" },
  { path: "/api/messages/{rik}/attachments/2" },
  { path: "/api/messages/{rik}/attachments/2?inline=1" },
  { path: "/api/messages/{rik}/attachments/0?inline=1" },
  { path: "/api/messages/{rik}/attachments/9" },
  { path: "/api/messages/{rik}/attachments/x" },
  { path: "/api/messages/{stor}" },
  { path: "/api/messages/{stor}/attachments/1" },
  { path: "/api/messages/{stor}/attachments/2?inline=1" },
  { path: "/api/messages/{stor}/attachments/3?inline=1" },
  { path: "/api/messages/{stor}/attachments/0?inline=1" },
  { path: "/api/messages/{stor}/source" },
  { path: "/api/messages/{stor}" },
  { method: "PATCH", path: "/api/messages/{lunch}", body: { seen: true, flagged: true } },
  { path: "/api/folders/{lasa}" },
  { path: "/api/folders/{lasa}/messages" },
  { method: "PATCH", path: "/api/messages/{lunch}", body: { seen: false } },
  { method: "PATCH", path: "/api/messages/{lunch}", body: { seen: "yes" } },
  { path: "/api/folders/{lasa}/messages" },
  { method: "POST", path: "/api/messages/{konto}/unsubscribe" },
  { method: "POST", path: "/api/messages/{lunch}/unsubscribe" },
  { path: "/api/image-senders" },
  { method: "POST", path: "/api/image-senders", body: { sender: " News@Shop.test " } },
  { method: "POST", path: "/api/image-senders", body: { sender: "@shop.test" } },
  { method: "POST", path: "/api/image-senders", body: { sender: "shop" } },
  { path: "/api/image-senders" },
  { method: "DELETE", path: "/api/image-senders/@SHOP.test" },
  { path: "/api/image-senders" },
  { method: "POST", path: "/api/messages/{faktura}/move", body: { folderId: "{skrap}" } },
  { method: "POST", path: "/api/messages/{lunch}/move", body: { folderId: "999999999" } },
  { method: "DELETE", path: "/api/messages/{konto}" },
  { path: "/api/folders/{lasa}/messages" },
  { path: "/api/folders/{skrap}/messages", until: listing(2) },
  // step 5: conversations
  { path: "/api/accounts/{u2}/folders", save: (b) => ({ samtal: b.find((f) => f.path === "Samtal").id, sent2: b.find((f) => f.path === "Sent").id }), compare: (a) => ({ status: a.status }) },
  { method: "POST", path: "/api/folders/{sent2}/sync" },
  { path: "/api/folders/{sent2}", until: (b) => b?.total === 1 && !!b?.lastSyncedAt && !b.syncing, compare: (a) => ({ status: a.status, total: a.body?.total }) },
  { method: "POST", path: "/api/folders/{samtal}/sync" },
  { path: "/api/folders/{samtal}", until: (b) => b?.total === 9 && !!b?.lastSyncedAt && !b.syncing },
  { path: "/api/folders/{samtal}/messages?threads=1", until: listing(5),
    save: (b) => Object.fromEntries(b.items.map((i) => [`t_${i.subject.toLowerCase().replace(/[^a-z]+/g, "_")}`, i.threadId])) },
  { path: "/api/folders/{samtal}/messages" },
  { path: "/api/folders/{samtal}/messages?threads=1&filter=unread" },
  { path: "/api/folders/{samtal}/messages?threads=1&filter=starred" },
  { path: "/api/folders/{samtal}/messages?threads=1&sort=date_asc&limit=2" },
  { path: "/api/folders/{samtal}/messages?threads=1&sort=subject" },
  { path: "/api/folders/{sent2}/messages?threads=1" },
  { path: "/api/threads/{t_re_offert_till_bo}?folderId={samtal}" },
  { path: "/api/threads/{t_re_kvartalsrapport}?folderId={samtal}" },
  { path: "/api/threads/{t_sv_projektplan_v_ren}?folderId={samtal}" },
  { path: "/api/threads/{t_re_offert_till_bo}?folderId={sent2}" },
  { path: "/api/threads/{t_re_offert_till_bo}" },
  { path: "/api/threads/999999999?folderId={samtal}" },
  { path: "/api/threads/abc?folderId={samtal}", known: "the reference fails (500) on a conversation id that isn't a number; Brevduva says it's invalid (400)" },
  // step 5: search
  { path: "/api/accounts/{u2}/search?q=" },
  { path: "/api/accounts/{u2}/search?q=räkning" },
  { path: "/api/accounts/{u2}/search?q=R%C3%84KNING" },
  { path: "/api/accounts/{u2}/search?q=%C3%85sa" },
  { path: "/api/accounts/{u2}/search?q=from:bo" },
  { path: "/api/accounts/{u2}/search?q=to:eva" },
  { path: "/api/accounts/{u2}/search?q=cc:bo" },
  { path: "/api/accounts/{u2}/search?q=subject:offert" },
  { path: "/api/accounts/{u2}/search?q=has:attachment" },
  { path: "/api/accounts/{u2}/search?q=has:foo" },
  { path: "/api/accounts/{u2}/search?q=is:unread%20in:samtal" },
  { path: "/api/accounts/{u2}/search?q=is:starred" },
  { path: "/api/accounts/{u2}/search?q=is:answered" },
  { path: "/api/accounts/{u2}/search?q=is:read%20in:inbox" },
  { path: "/api/accounts/{u2}/search?q=is:bogus" },
  { path: "/api/accounts/{u2}/search?q=label:work" },
  { path: "/api/accounts/{u2}/search?q=label:%22%22" },
  { path: "/api/accounts/{u2}/search?q=after:2026-11-05%20before:2026-11-08" },
  { path: "/api/accounts/{u2}/search?q=after:yesterday" },
  { path: "/api/accounts/{u2}/search?q=in:sent" },
  { path: "/api/accounts/{u2}/search?q=in:samtal%20-lunch" },
  { path: "/api/accounts/{u2}/search?q=%22offert%20till%22" },
  { path: "/api/accounts/{u2}/search?q=kvartal" },
  { path: "/api/accounts/{u2}/search?q=foo:bar" },
  { path: "/api/accounts/{u2}/search?q=in:trash" },
  { path: "/api/accounts/{u2}/search?q=folder:arkiv" },
  { path: "/api/accounts/{u2}/search?q=-from:asa1%20in:inbox" },
  { path: "/api/accounts/{u2}/search?q=offert&scope=folder&folderId={samtal}" },
  { path: "/api/accounts/{u2}/search?q=r%C3%A4kning&limit=2" },
  { path: "/api/accounts/{u2}/search?q=nothing-matches-this" },
  { path: "/api/accounts/{u2}/search?q=50%25_off" },
  { path: "/api/accounts/{u2}/search?q=r%C3%A4kning&limit=2", save: (b) => ({ nd: b.next?.date, ni: b.next?.id }) },
  { path: "/api/accounts/{u2}/search?q=r%C3%A4kning&limit=2&beforeDate={nd}&beforeId={ni}" },
  { path: `/api/accounts/{u2}/search?q=${"a%20".repeat(31)}` },
  { path: `/api/accounts/{u2}/search?q=${"a".repeat(1001)}` },
  { path: "/api/accounts/nope/search?q=x", known: "the reference fails (500) on an account id that isn't a UUID (its database refused the type); Brevduva finds no such account (an empty result)" },
  // the local index of message text
  { path: "/api/accounts/{u2}/index" },
  { method: "PATCH", path: "/api/accounts/{u2}/index", body: { enabled: "yes" } },
  { method: "PATCH", path: "/api/accounts/{u2}/index", body: {} },
  { method: "PATCH", path: "/api/accounts/{u2}/index", body: { enabled: true }, compare: (a) => ({ status: a.status, enabled: a.body?.enabled, total: a.body?.total }) },
  { path: "/api/accounts/{u2}/index", until: (b) => b && b.indexed === b.total && !b.running },
  { path: "/api/accounts/{u2}/search?q=v%C3%A4lkommen" },
  { path: "/api/accounts/{u2}/search?q=kvitto" },
  { path: "/api/accounts/{u2}/search?q=%22hej%20d%C3%A5%22" },
  { path: "/api/accounts/{u2}/search?q=betala%20-nu" },
  { path: "/api/accounts/{u2}/search?q=v%C3%A4lkommen&text=1" },
  { path: "/api/accounts/{u2}/search?q=from:shop%20v%C3%A4lk&text=1" },
  { method: "PATCH", path: "/api/accounts/{u2}/index", body: { enabled: false } },
  { path: "/api/accounts/{u2}/search?q=v%C3%A4lkommen" },
  { path: "/api/accounts/nope/index", known: "the reference fails (500) on an account id that isn't a UUID (its database refused the type); Brevduva finds no such account (404)" },
  { method: "PATCH", path: "/api/accounts/nope/index", body: { enabled: true }, known: "the reference fails (500) on an account id that isn't a UUID (its database refused the type); Brevduva finds no such account (404)" },
  // step 6: writing mail; what each service sent is read back from Mailpit
  { method: "PATCH", path: "/api/prefs", body: { readReceipts: "ask" } },
  { method: "POST", path: "/api/accounts/{u2}/identities", save: (b) => ({ two: b.id }),
    body: { name: "Sync Två", email: "two@example.test", signatureHtml: "<p>Hälsningar<br>Sync</p>", signatureText: "Hälsningar\nSync", replyTo: "svar@example.test" } },
  // plain text, Cc and Bcc, a reply
  { method: "POST", path: "/api/accounts/{u2}/send", mail: true, body: { to: ["Bo <bo@example.test>"], cc: ["\"Berg, Eva\" <eva@example.test>"],
    bcc: ["dold@example.test"], subject: "Räkning 12", text: "Hej Bo,\n\nhär är den.\n", inReplyTo: "<m1@example.test>", references: ["<m1@example.test>", "<m2@example.test>"] } },
  // rich text with the same picture twice, the signature, Reply-To, a read receipt and a file given as its content
  { method: "POST", path: "/api/accounts/{u2}/send", mail: true, body: { identityId: "{two}", to: ["bo@example.test"], subject: "Bild", readReceipt: true,
    html: '<p>Se <img src="data:image/png;base64,iVBORw0KGgo="> och <img src="data:image/png;base64,iVBORw0KGgo="></p><div data-signature="true"><p>Hälsningar<br>Sync</p></div>',
    attachments: [{ filename: "a.txt", contentType: "text/plain", contentBase64: "aGVq" }] } },
  // a message forwarded as an attachment
  { method: "POST", path: "/api/accounts/{u2}/send", mail: true, body: { to: ["bo@example.test"], subject: "Fwd: Rik", text: "Se bifogat.", attachments: [{ messageId: "{rik}" }] } },
  // uploads
  { method: "POST", path: "/api/uploads", upload: { name: "lista.txt", type: "text/plain", content: "köp mjölk" }, save: (b) => ({ up: b.id }) },
  { path: "/api/uploads/{up}" },
  { method: "POST", path: "/api/accounts/{u2}/send", mail: true, body: { to: ["bo@example.test"], subject: "Med fil", text: "Fil.", attachments: [{ uploadId: "{up}", filename: "inköp.txt" }] } },
  { method: "POST", path: "/api/accounts/{u2}/send", body: { to: ["bo@example.test"], subject: "Två", text: "x", attachments: [{ uploadId: "{up}" }, { uploadId: "{up}" }] } },
  { method: "DELETE", path: "/api/uploads/{up}" },
  { path: "/api/uploads/{up}" },
  { method: "POST", path: "/api/accounts/{u2}/send", body: { to: ["bo@example.test"], subject: "Borta", text: "x", attachments: [{ uploadId: "{up}" }] } },
  // refused
  { method: "POST", path: "/api/accounts/{u2}/send", body: { to: [] } },
  { method: "POST", path: "/api/accounts/{u2}/send", body: { subject: "x" } },
  { method: "POST", path: "/api/accounts/{u2}/send", body: { to: ["x <evil@x.test> <friend@y.test>"] } },
  { method: "POST", path: "/api/accounts/{u2}/send", body: { to: ["bo@example.test"], delaySeconds: 61 } },
  { method: "POST", path: "/api/accounts/{u2}/send", body: { to: ["bo@example.test"], identityId: "00000000-0000-4000-8000-000000000000" } },
  { method: "POST", path: "/api/accounts/{u2}/send", body: { to: ["bo@example.test"], sendAt: "2031-01-01T00:00:00Z" } },
  { method: "POST", path: "/api/accounts/{u2}/send", body: { to: ["bo@example.test"], sendAt: "tomorrow" } },
  { method: "POST", path: "/api/accounts/00000000-0000-4000-8000-000000000000/send", body: { to: ["bo@example.test"] } },
  // the outbox: undo send, send later, send now
  { method: "POST", path: "/api/accounts/{u2}/send", body: { to: ["bo@example.test"], subject: "Ångra", text: "x", delaySeconds: 60 }, save: (b) => ({ ob: b.outboxId }) },
  { path: "/api/outbox" },
  { method: "POST", path: "/api/outbox/{ob}/cancel" },
  { method: "POST", path: "/api/outbox/{ob}/cancel" },
  { path: "/api/outbox" },
  { method: "POST", path: "/api/accounts/{u2}/send", body: { to: ["bo@example.test"], subject: "Senare", text: "Sedan.", sendAt: new Date(Date.now() + 86_400_000).toISOString() },
    save: (b) => ({ ob2: b.outboxId }) },
  { path: "/api/outbox" },
  { method: "POST", path: "/api/outbox/{ob2}/send-now", mail: true },
  { path: "/api/outbox", until: (b) => Array.isArray(b) && b.length === 0 },
  { method: "POST", path: "/api/accounts/{u2}/send", mail: true, body: { to: ["bo@example.test"], subject: "Snart", text: "Om en sekund.", delaySeconds: 1 } },
  { path: "/api/outbox", until: (b) => Array.isArray(b) && b.length === 0 },
  { method: "DELETE", path: "/api/outbox/{ob}" },
  // drafts: saved, replaced, opened again, sent (which removes it)
  { method: "POST", path: "/api/accounts/{u2}/sync" },
  { path: "/api/accounts/{u2}/folders", until: (b) => synced(b) && b.some((f) => f.path === "Kvitto"), compare: (a) => ({ status: a.status }),
    save: (b) => ({ drafts: b.find((f) => f.specialUse === "\\Drafts").id, kvitto: b.find((f) => f.path === "Kvitto").id }) },
  { method: "POST", path: "/api/accounts/{u2}/drafts", save: (b) => ({ d1: b.uid }), compare: (a) => ({ ...a, body: a.body && { ...a.body, uid: typeof a.body.uid } }),
    body: { to: ["Bo <bo@example.test>"], bcc: ["dold@example.test"], subject: "Utkast", text: "Första", attachments: [{ filename: "u.txt", contentType: "text/plain", contentBase64: "dXRrYXN0" }] } },
  { method: "POST", path: "/api/accounts/{u2}/drafts", save: (b) => ({ d2: b.uid }), compare: (a) => ({ ...a, body: a.body && { ...a.body, uid: typeof a.body.uid } }),
    body: { to: ["Bo <bo@example.test>", "eva@example.test"], bcc: ["dold@example.test"], subject: "Utkast", html: "<p>Andra <b>versionen</b></p>", readReceipt: true,
      inReplyTo: "<m1@example.test>", references: ["<m1@example.test>"], replacesUid: "{d1}", attachments: [{ filename: "u.txt", contentType: "text/plain", contentBase64: "dXRrYXN0" }] } },
  { method: "POST", path: "/api/folders/{drafts}/sync", compare: (a) => ({ status: a.status }) },
  { path: "/api/folders/{drafts}/messages", until: (b, v) => b?.items?.some((i) => i.uid === String(v.d2)), compare: (a) => ({ status: a.status }),
    save: (b, v) => ({ dm: b.items.find((i) => i.uid === String(v.d2)).id }) },
  { path: "/api/messages/{dm}/draft", compare: (a) => ({ ...a, body: a.body && { ...a.body, uid: typeof a.body.uid, text: a.body.text?.replace(/\s+/g, " ").trim() } }) },
  { path: "/api/messages/{rik}/draft" },
  { method: "POST", path: "/api/accounts/{u2}/send", mail: true, body: { to: ["bo@example.test"], subject: "Utkast", text: "Klart.", draftUid: "{d2}" } },
  // both services' drafts were sent, so Drafts empties
  { method: "POST", path: "/api/folders/{drafts}/sync", compare: (a) => ({ status: a.status }) },
  { path: "/api/folders/{drafts}/messages", until: (b) => Array.isArray(b?.items) && b.items.length === 0 },
  { method: "DELETE", path: "/api/accounts/{u2}/drafts/999999" },
  // templates
  { path: "/api/templates" },
  { method: "POST", path: "/api/templates", body: { name: "Tack", subject: "Tack!", html: "<p>Tack</p>" }, save: (b) => ({ tpl: b.id }) },
  { method: "POST", path: "/api/templates", body: { name: "  " } },
  { method: "POST", path: "/api/templates", body: { name: "Ärende" } },
  { method: "PATCH", path: "/api/templates/{tpl}", body: { name: "Tack så mycket" } },
  { path: "/api/templates" },
  { method: "DELETE", path: "/api/templates/{tpl}" },
  { method: "DELETE", path: "/api/templates/{tpl}" },
  { method: "PATCH", path: "/api/templates/{tpl}", body: { name: "x" } },
  // read receipts (each service answers its own request) and leaving a list by mail
  { method: "POST", path: "/api/folders/{kvitto}/sync" },
  { path: "/api/folders/{kvitto}/messages", until: listing(3), compare: (a) => ({ status: a.status }),
    save: (b, v) => ({ kv: b.items.find((i) => i.subject === `Kvitto ${v.who}`).id, lista: b.items.find((i) => i.subject === "Veckobrev").id }) },
  { path: "/api/messages/{kv}", compare: (a) => ({ status: a.status, receiptTo: a.body?.receiptTo }) },
  { method: "PATCH", path: "/api/prefs", body: { readReceipts: "never" } },
  { method: "POST", path: "/api/messages/{kv}/receipt", body: { send: true } },
  { method: "PATCH", path: "/api/prefs", body: { readReceipts: "ask" } },
  { method: "POST", path: "/api/messages/{kv}/receipt", body: {} },
  { method: "POST", path: "/api/messages/{kv}/receipt", body: { send: true }, mail: true,
    // the report names the program that sent it, so its size differs by that much
    compare: (a) => JSON.parse(JSON.stringify({ ...a, mail: a.mail?.map((m) => ({ ...m, attachments: m.attachments.map(({ size, ...f }) => f) })) }).replace(/node|rust/g, "(who)")) },
  { method: "POST", path: "/api/messages/{kv}/receipt", body: { send: true } },
  { method: "POST", path: "/api/messages/{lista}/unsubscribe", mail: true,
    known: "the list's mailto asks for the subject \"bye\": Brevduva sends it (some lists need it to act), the reference always wrote \"unsubscribe\" (1.3.3)" },
  // step 7: labels, saved searches, bulk changes, Undo, snoozing, the combined inbox, working offline
  { method: "POST", path: "/api/accounts", body: ch1, save: (b) => ({ ch: b.id }), compare: (a) => ({ status: a.status }) },
  { path: "/api/accounts/{ch}/folders", until: synced, compare: (a) => ({ status: a.status }),
    save: (b) => ({ in3: b.find((f) => f.specialUse === "\\Inbox").id, proj: b.find((f) => f.path === "Projekt").id,
      trash3: b.find((f) => f.specialUse === "\\Trash").id, junk3: b.find((f) => f.specialUse === "\\Junk").id }) },
  { path: "/api/folders/{in3}/messages", until: listing(4), save: bySubject("e_") },
  { path: "/api/accounts/{ch}/labels" },
  { method: "POST", path: "/api/accounts/{ch}/labels", body: { name: "Arbete Ö" } },
  { method: "POST", path: "/api/accounts/{ch}/labels", body: { name: "!!!" } },
  { method: "POST", path: "/api/accounts/{ch}/labels", body: { name: "  " } },
  { method: "POST", path: "/api/accounts/{ch}/labels", body: { name: "arbete ö", color: "#000000" } },
  { method: "POST", path: "/api/accounts/{ch}/labels", body: { name: "Privat" } },
  { method: "POST", path: "/api/accounts/{ch}/labels", body: { name: "Färg", color: "red" } },
  { method: "PATCH", path: "/api/accounts/{ch}/labels/arbete-o", body: { color: "#ABCDEF" } },
  { method: "PATCH", path: "/api/accounts/{ch}/labels/nope", body: { name: "x" } },
  { path: "/api/accounts/{ch}/labels" },
  { method: "DELETE", path: "/api/accounts/{ch}/labels/privat" },
  { path: "/api/accounts/{ch}/labels" },
  { path: "/api/accounts/{ch}/saved-searches" },
  { method: "POST", path: "/api/accounts/{ch}/saved-searches", body: { name: "Olästa", query: "is:unread" }, save: (b) => ({ sid: b.id }) },
  { method: "POST", path: "/api/accounts/{ch}/saved-searches", body: { name: "", query: "x" } },
  { method: "POST", path: "/api/accounts/{ch}/saved-searches", body: { name: "Åsa", query: " from:asa " } },
  { path: "/api/accounts/{ch}/saved-searches" },
  { method: "DELETE", path: "/api/accounts/{ch}/saved-searches/{sid}" },
  { method: "DELETE", path: "/api/accounts/{ch}/saved-searches/abc" },
  { path: "/api/accounts/{ch}/saved-searches" },
  { path: "/api/pending" },
  // bulk: refused
  { method: "POST", path: "/api/messages/bulk", body: { action: "bogus" } },
  { method: "POST", path: "/api/messages/bulk", body: { action: "read", scope: "folder" } },
  { method: "POST", path: "/api/messages/bulk", body: { action: "read", threadIds: ["1"] } },
  { method: "POST", path: "/api/messages/bulk", body: { action: "move", messageIds: ["{e_ett}"] } },
  { method: "POST", path: "/api/messages/bulk", body: { action: "label", messageIds: ["{e_ett}"] } },
  { method: "POST", path: "/api/messages/bulk", body: { action: "snooze", messageIds: ["{e_ett}"], until: "2020-01-01T00:00:00Z" } },
  { method: "POST", path: "/api/messages/bulk", body: { action: "snooze", messageIds: ["{e_ett}"], until: "soon" } },
  { method: "POST", path: "/api/messages/bulk", body: { action: "read" } },
  // flags, labels
  { method: "POST", path: "/api/messages/bulk", body: { action: "read", scope: "folder", folderId: "{in3}" } },
  { method: "POST", path: "/api/messages/bulk", body: { action: "label", label: "arbete-o", messageIds: ["{e_ett}", "{e_tva}"] } },
  { method: "POST", path: "/api/messages/bulk", body: { action: "unlabel", label: "arbete-o", messageIds: ["{e_tva}"] } },
  { method: "POST", path: "/api/messages/bulk", body: { action: "star", messageIds: ["{e_tre}"] } },
  { method: "POST", path: "/api/messages/bulk", body: { action: "unread", scope: "folder", folderId: "{in3}", unreadOnly: true } },
  { path: "/api/folders/{in3}/messages" },
  { path: "/api/folders/{in3}" },
  { path: "/api/accounts/{ch}/search?q=label:arbete-o" },
  // a move, undone; Undo works once
  { method: "POST", path: "/api/messages/bulk", body: { action: "move", messageIds: ["{e_fyra}"], targetFolderId: "{proj}" }, save: (b) => ({ u1: b.undo }) },
  { path: "/api/folders/{in3}/messages" },
  { path: "/api/folders/{proj}/messages", until: listing(1) },
  { method: "POST", path: "/api/undo/{u1}" },
  { method: "POST", path: "/api/undo/{u1}" },
  { method: "POST", path: "/api/undo/00000000-0000-4000-8000-000000000000" },
  { path: "/api/folders/{in3}/messages", until: listing(4), save: bySubject("e_") },
  { path: "/api/folders/{proj}/messages", until: listing(0) },
  // delete: to the Trash, then from there for good
  { method: "POST", path: "/api/messages/bulk", body: { action: "delete", messageIds: ["{e_fyra}"] }, compare: (a) => ({ ...a, body: a.body && { ...a.body, undo: typeof a.body.undo } }) },
  { path: "/api/folders/{trash3}/messages", until: listing(1), save: bySubject("t_") },
  { method: "POST", path: "/api/messages/bulk", body: { action: "delete", messageIds: ["{t_fyra}"] } },
  { path: "/api/folders/{trash3}/messages" },
  // copy; spam and back
  { method: "POST", path: "/api/messages/bulk", body: { action: "copy", messageIds: ["{e_tre}"], targetFolderId: "{proj}" } },
  { path: "/api/folders/{proj}/messages", until: listing(1) },
  { method: "POST", path: "/api/messages/bulk", body: { action: "spam", messageIds: ["{e_tva}"] }, compare: (a) => ({ ...a, body: a.body && { ...a.body, undo: typeof a.body.undo } }) },
  { path: "/api/folders/{junk3}/messages", until: listing(1), save: bySubject("j_") },
  { method: "POST", path: "/api/messages/bulk", body: { action: "notspam", messageIds: ["{j_tva}"] }, compare: (a) => ({ ...a, body: a.body && { ...a.body, undo: typeof a.body.undo } }) },
  { path: "/api/folders/{in3}/messages", until: listing(3), save: bySubject("e_") },
  // snoozed for a few seconds: to "Snoozed" (made the first time), then back, unread
  { method: "POST", path: "/api/messages/bulk", body: { action: "snooze", messageIds: ["{e_ett}"], until: "{soon}" },
    before: (v) => { v.soon = new Date(Date.now() + 4000).toISOString(); }, compare: (a) => ({ ...a, body: a.body && { ...a.body, undo: typeof a.body.undo } }) },
  { path: "/api/folders/{in3}/messages", until: listing(2) },
  { path: "/api/accounts/{ch}/folders", compare: (a) => ({ status: a.status, snoozed: a.body?.some((f) => f.path === "Snoozed") }) },
  { method: "POST", path: "/api/folders/{in3}/sync", compare: (a) => ({ status: a.status }) },
  { path: "/api/folders/{in3}/messages", until: listing(3), save: bySubject("e_") },
  // the combined inbox (this account's and u02's)
  { path: "/api/unified/messages?limit=2", save: (b) => ({ ucur: encodeURIComponent(JSON.stringify(b.next)) }) },
  { path: "/api/unified/messages?limit=2&cursor={ucur}" },
  { path: "/api/unified/messages?filter=unread&limit=3" },
  { path: "/api/unified/messages?sort=date_asc&limit=1" },
  // offline: the mail server can't be reached, so changes are made here and queued
  { run: () => Promise.all(proxies.map((p) => p.down())) },
  { method: "PATCH", path: "/api/messages/{e_tre}", body: { seen: true } },
  { method: "POST", path: "/api/messages/bulk", body: { action: "move", messageIds: ["{e_tva}"], targetFolderId: "{proj}" } },
  { method: "POST", path: "/api/messages/bulk", body: { action: "copy", messageIds: ["{e_ett}"], targetFolderId: "{proj}" } },
  { method: "DELETE", path: "/api/messages/{e_ett}" },
  { path: "/api/pending" },
  { path: "/api/folders/{in3}/messages" },
  { path: "/api/folders/{proj}/messages", compare: waiting },
  { path: "/api/folders/{trash3}/messages", compare: waiting },
  { run: () => Promise.all(proxies.map((p) => p.up())) },
  { method: "POST", path: "/api/folders/{in3}/sync", compare: (a) => ({ status: a.status }) },
  { path: "/api/pending", until: (b) => b?.mail === 0 },
  { method: "POST", path: "/api/folders/{proj}/sync", compare: (a) => ({ status: a.status }) },
  { path: "/api/folders/{proj}/messages", until: (b) => b?.items?.length === 2 && b.items.every((i) => Number(i.uid) > 0) },
  { method: "POST", path: "/api/folders/{trash3}/sync", compare: (a) => ({ status: a.status }) },
  { path: "/api/folders/{trash3}/messages", until: (b) => b?.items?.length === 1 && b.items.every((i) => Number(i.uid) > 0) },
  { path: "/api/folders/{in3}/messages" },
  { method: "DELETE", path: "/api/accounts/{ch}" },
  // step 8: calendars and contacts (Radicale)
  { path: "/api/dav/accounts" },
  { method: "POST", path: "/api/dav/accounts", body: { ...davAccount, password: "wrong" } },
  { method: "POST", path: "/api/dav/accounts", body: {} },
  { method: "POST", path: "/api/dav/accounts", body: { useNextcloud: true } },
  { method: "POST", path: "/api/dav/accounts", body: { url: "ftp://x", username: "a", password: "b" } },
  { method: "POST", path: "/api/dav/accounts", body: davAccount, compare: davUser,
    save: (b) => ({ dav: b.id, book: b.addressBooks[0]?.id, work: b.calendars.find((c) => c.name === "Jobb")?.id, home: b.calendars.find((c) => c.name === "Hemma")?.id }) },
  { method: "POST", path: "/api/dav/accounts", body: davAccount },
  { path: "/api/dav/accounts", compare: davUser },
  { path: "/api/addressbook/books" },
  { path: "/api/addressbook/cards?refresh=1", save: (b) => Object.fromEntries([...b.cards, ...b.groups].map((c) => [`c_${c.name.split(" ")[0].toLowerCase().replace("å", "a")}`, c.id])) },
  { path: "/api/addressbook/card?id={c_asa}" },
  { path: "/api/addressbook/card?id={c_bo}" },
  { path: "/api/addressbook/card?id={c_teamet}" },
  { path: "/api/addressbook/card?id=nonsense" },
  { path: "/api/contacts?q=%C3%85sa" },
  { path: "/api/contacts?q=example&limit=2" },
  { path: "/api/contacts?q=" },
  { path: "/api/addressbook/groups?q=v%C3%A4n" },
  { path: "/api/addressbook/groups?q=team" },
  { path: "/api/addressbook/teams" },
  { method: "POST", path: "/api/addressbook/cards", body: { bookId: "{book}" } },
  { method: "POST", path: "/api/addressbook/cards", body: { bookId: "{book}", name: "Ny Person", emails: [{ type: "work", value: "ny@example.test" }],
    phones: [{ type: "Stugan", value: "070-222" }], birthday: "--05-06", categories: ["Vänner"] }, save: (b) => ({ c_ny: b.id }) },
  { path: "/api/addressbook/card?id={c_ny}", known: "a name given in one field gets a real N (family and given name) in Brevduva; the reference wrote an empty one" },
  { method: "PUT", path: "/api/addressbook/card?id={c_asa}", body: { etag: "\"old\"", name: "Åsa B" } },
  { method: "PUT", path: "/api/addressbook/card?id={c_asa}", body: { name: "" } },
  { method: "PUT", path: "/api/addressbook/card?id={c_asa}", body: { name: "Åsa Berg-Ek", given: "Åsa", family: "Berg-Ek", org: "Acme, Sälj", emails: [{ type: "work", value: "asa@example.test" }] } },
  { path: "/api/addressbook/card?id={c_asa}" },
  { method: "PATCH", path: "/api/addressbook/card/groups?id={c_bo}", body: { add: ["Styrelse"], remove: ["Vänner"] } },
  { method: "PATCH", path: "/api/addressbook/card/groups?id={c_bo}", body: {} },
  { method: "PATCH", path: "/api/addressbook/card/groups?id={c_teamet}", body: { add: ["x"] } },
  { method: "POST", path: "/api/addressbook/groups", body: { bookId: "{book}", name: "Lunch", members: ["{c_asa}", "{c_bo}"] }, save: (b) => ({ c_lunch: b.id }) },
  { method: "POST", path: "/api/addressbook/groups", body: { bookId: "{book}", name: "  " } },
  { method: "PATCH", path: "/api/addressbook/group?id={c_lunch}", body: { remove: ["{c_asa}"], add: ["{c_inga}"], name: "Lunchgänget" } },
  { method: "PATCH", path: "/api/addressbook/group?id={c_bo}", body: { name: "x" } },
  { path: "/api/addressbook/cards" },
  { path: "/api/addressbook/groups?q=lunch" },
  { method: "DELETE", path: "/api/addressbook/card?id={c_ny}" },
  { method: "PATCH", path: "/api/dav/collections/{book}", body: { enabled: false } },
  { path: "/api/addressbook/books" },
  { path: "/api/addressbook/card?id={c_asa}" },
  { method: "PATCH", path: "/api/dav/collections/{book}", body: { enabled: true } },
  { path: "/api/addressbook/cards" },
  { method: "PATCH", path: "/api/dav/collections/{work}", body: { color: "#ABCDEF" } },
  { method: "PATCH", path: "/api/dav/collections/{work}", body: { color: "blue" } },
  { run: async () => { colourWritten = true; } },
  { method: "PATCH", path: "/api/dav/accounts/{dav}", body: { name: "Min server" }, compare: davUser },
  { method: "PATCH", path: "/api/dav/accounts/{dav}", body: { password: "wrong" } },
  { method: "POST", path: "/api/dav/accounts/{dav}/refresh", compare: davUser },
  { method: "PATCH", path: "/api/dav/accounts/00000000-0000-4000-8000-000000000000", body: { name: "x" } },
  // step 8: the calendar view
  { path: "/api/calendar/calendars", compare: davUser },
  { path: "/api/calendar/events" },
  { path: "/api/calendar/events?from=2030-02-01&to=2030-01-01" },
  { path: "/api/calendar/events?from=2030-01-01&to=2031-03-01" },
  { path: "/api/calendar/events?from=2030-01-01T00:00:00.000Z&to=2030-02-01T00:00:00.000Z&refresh=1", compare: (a) => ({ ...a, body: a.body && { ...a.body, errors: a.body.errors?.map((e) => ({ ...e, syncedAt: e.syncedAt && "(time)" })) } }),
    save: (b) => Object.fromEntries(b.events.map((e) => [`e_${e.title.split(" ")[0].toLowerCase().replace("ö", "o")}_${e.start.slice(5, 10).replace("-", "")}`, e.id])) },
  { path: "/api/calendar/events?from=2030-01-13&to=2030-01-15" },
  { path: "/api/calendar/events?from=2033-06-01T00:00:00Z&to=2033-06-03T00:00:00Z" },
  { method: "POST", path: "/api/calendar/events", body: { calendarId: "{work}", title: "Inget slut", start: "2030-01-22T10:00:00.000Z" } },
  { method: "POST", path: "/api/calendar/events", body: { calendarId: "{work}", start: "x", end: "y" } },
  { method: "POST", path: "/api/calendar/events", body: { calendarId: "{work}", start: "2030-01-22T10:00:00.000Z", end: "2030-01-22T11:00:00.000Z", repeat: "hourly" } },
  { method: "POST", path: "/api/calendar/events", body: { calendarId: "nonsense", start: "2030-01-22T10:00:00.000Z", end: "2030-01-22T11:00:00.000Z" } },
  { method: "POST", path: "/api/calendar/events", body: { title: "x" } },
  { method: "POST", path: "/api/calendar/events", body: { calendarId: "{work}", title: "Planering", start: "2030-01-22T10:00:00.000Z", end: "2030-01-22T09:00:00.000Z", location: "Rum 2", repeat: "weekly" },
    save: (b) => ({ e_plan: b.id }) },
  { method: "POST", path: "/api/calendar/events", body: { calendarId: "{home}", title: "Ledig", start: "2030-01-24", end: "2030-01-25", allDay: true }, save: (b) => ({ e_ledig: b.id }) },
  { path: "/api/calendar/events?from=2030-01-20&to=2030-02-06" },
  { method: "PATCH", path: "/api/calendar/event?id={e_standup_0121}", body: { scope: "occurrence", title: "Standup (lång)", start: "2030-01-21T08:00:00.000Z", end: "2030-01-21T09:00:00.000Z" } },
  { method: "PATCH", path: "/api/calendar/event?id={e_standup_0128}", body: { scope: "series", title: "Morgonmöte", start: "2030-01-28T08:30:00.000Z", end: "2030-01-28T08:45:00.000Z", occurrenceStart: "2030-01-28T08:00:00.000Z" } },
  { method: "PATCH", path: "/api/calendar/event?id={e_lunch_0110}", body: { title: "Lunch", location: "", description: "Ny text", repeat: "monthly" } },
  { method: "PATCH", path: "/api/calendar/event?id={e_lunch_0110}", body: { scope: "all" } },
  { method: "PATCH", path: "/api/calendar/event?id={e_lunch_0110}", body: { start: "nonsense", end: "2030-01-10T13:00:00.000Z" } },
  { method: "PATCH", path: "/api/calendar/event?id={e_plan}", body: { title: "Planering 2", allDay: true, start: "2030-01-23", end: "2030-01-23", repeat: "none" } },
  { method: "PATCH", path: "/api/calendar/event?id=nonsense", body: { title: "x" } },
  { method: "PATCH", path: "/api/calendar/event", body: { title: "x" } },
  { method: "POST", path: "/api/calendar/event/answer?id={e_styrelsemote_0120}", body: { answer: "MAYBE" } },
  { method: "POST", path: "/api/calendar/event/answer?id={e_lunch_0110}", body: { answer: "ACCEPTED" } },
  { method: "POST", path: "/api/calendar/event/answer?id={e_styrelsemote_0120}", body: { answer: "TENTATIVE" }, known: "the organizer is told: Brevduva mails your answer (REPLY) when the calendar server doesn't send it itself; the reference left it to the server" },
  { path: "/api/calendar/events?from=2030-01-01&to=2030-02-06",
    save: (b) => Object.fromEntries(b.events.map((e) => [`f_${e.title.split(" ")[0].toLowerCase().replace("ö", "o")}_${e.start.slice(5, 10).replace("-", "")}`, e.id])) },
  { method: "DELETE", path: "/api/calendar/event?id={f_morgonmote_0130}&scope=occurrence" },
  { method: "DELETE", path: "/api/calendar/event?id={f_standup_0114}&scope=occurrence" },
  { method: "DELETE", path: "/api/calendar/event?id={f_standup_0121}" },
  { method: "DELETE", path: "/api/calendar/event?id={e_standup_0130}&scope=occurrence" },
  { method: "DELETE", path: "/api/calendar/event?id={e_standup_0114}&scope=occurrence" },
  { method: "DELETE", path: "/api/calendar/event?id={e_ledig}" },
  { method: "DELETE", path: "/api/calendar/event?id={e_ledig}" },
  { method: "DELETE", path: "/api/calendar/event?id={e_promenad_0105}" },
  { path: "/api/calendar/events?from=2030-01-01&to=2030-02-06&refresh=1" },
  { method: "PATCH", path: "/api/dav/collections/{home}", body: { enabled: false } },
  { path: "/api/calendar/events?from=2030-01-10&to=2030-01-20" },
  { path: "/api/calendar/calendars", compare: davUser },
  // step 8: invitations by mail
  { path: "/api/accounts/{u2}/folders", save: (b) => ({ inbj: b.find((f) => f.path === "Inbjudan").id }), compare: (a) => ({ status: a.status }) },
  { method: "POST", path: "/api/folders/{inbj}/sync" },
  { path: "/api/folders/{inbj}/messages", until: listing(7), save: (b) => Object.fromEntries(b.items.map((i) => [`i_${i.subject.toLowerCase().replace(/[^a-z]/g, "")}`, i.id])) },
  { path: "/api/accounts/{u2}/calendar", compare: davUser },
  { path: "/api/messages/{i_nyinbjudan}/invite", until: (b) => b?.imported === "tentative" },
  { path: "/api/messages/{i_lunch}/invite" },
  { method: "POST", path: "/api/messages/{i_lunch}/invite/add" },
  { method: "POST", path: "/api/messages/{i_lunch}/invite/answer", body: { answer: "accepted" } },
  { path: "/api/messages/{i_inbjudan}/invite" },
  { method: "POST", path: "/api/messages/{i_inbjudan}/invite/add" },
  { method: "POST", path: "/api/messages/{i_inbjudan}/invite/add" },
  { path: "/api/messages/{i_inbjudan}/invite" },
  { method: "POST", path: "/api/messages/{i_inbjudan}/invite/answer", body: { answer: "maybe" } },
  { method: "POST", path: "/api/messages/{i_inbjudan}/invite/answer", body: {} },
  { method: "POST", path: "/api/messages/{i_inbjudan}/invite/answer", body: { answer: "accepted" }, known: "the organizer is told: Brevduva mails your answer (REPLY) when the calendar server doesn't send it itself; the reference left it to the server" },
  { path: "/api/messages/{i_inbjudan}/invite" },
  { method: "POST", path: "/api/messages/{i_ndrad}/invite/add" },
  { path: "/api/messages/{i_ndrad}/invite" },
  { path: "/api/messages/{i_gammalkalender}/invite" },
  { method: "POST", path: "/api/messages/{i_gammalkalender}/invite/answer", body: { answer: "declined" }, known: "the organizer is told: Brevduva mails your answer (REPLY) when the calendar server doesn't send it itself; the reference left it to the server" },
  { path: "/api/messages/{i_outlook}/invite" },
  { method: "POST", path: "/api/messages/{i_outlook}/invite/answer", body: { answer: "tentative" }, known: "the organizer is told: Brevduva mails your answer (REPLY) when the calendar server doesn't send it itself; the reference left it to the server" },
  { path: "/api/calendar/events?from=2030-01-24&to=2030-01-28", compare: tiesByUid },
  { path: "/api/calendar/events?from=2026-07-24&to=2026-07-25" },
  { method: "POST", path: "/api/accounts/{u2}/calendar/sync" },
  { path: "/api/folders/{inbj}/messages", known: "an answered invitation is marked read; the reference's own internal request for that was refused (no desktop token)" },
  { method: "POST", path: "/api/messages/{i_instlld}/invite/answer", body: { answer: "accepted" } },
  { method: "POST", path: "/api/messages/{i_instlld}/invite/add" },
  { path: "/api/messages/{i_instlld}/invite" },
  { path: "/api/calendar/events?from=2030-01-24&to=2030-01-26", compare: tiesByUid },
  { path: "/api/messages/999999/invite" },
  { method: "PUT", path: "/api/accounts/{u2}/calendar/collection", body: { collectionId: "x" } },
  { method: "PUT", path: "/api/accounts/{u2}/calendar/collection", body: {} },
  { method: "PUT", path: "/api/accounts/{u2}/calendar/collection", body: { collectionId: "00000000-0000-4000-8000-000000000000" } },
  { method: "PUT", path: "/api/accounts/00000000-0000-4000-8000-000000000000/calendar/collection", body: { collectionId: "{home}" }, known: "an unknown account: 404 here, a server error (500) in the reference" },
  { method: "PUT", path: "/api/accounts/{u2}/calendar/collection", body: { collectionId: "{home}", autoImport: true } },
  { path: "/api/accounts/{u2}/calendar", compare: davUser },
  { method: "DELETE", path: "/api/accounts/{u2}/calendar" },
  { path: "/api/accounts/{u2}/calendar", compare: davUser },
  { method: "DELETE", path: "/api/accounts/00000000-0000-4000-8000-000000000000/calendar", known: "an unknown account: 404 here, a server error (500) in the reference" },
  { path: "/api/accounts/00000000-0000-4000-8000-000000000000/calendar" },
  { method: "PUT", path: "/api/accounts/{u2}/calendar", body: {} },
  { method: "PUT", path: "/api/accounts/{u2}/calendar", body: { calendarUrl: "", autoImport: "yes" } },
  { method: "PUT", path: "/api/accounts/{u2}/calendar", body: { calendarUrl: "https://x.test/c/", useConnection: true } },
  { method: "POST", path: "/api/accounts/{u2}/calendar/discover", body: {} },
  { method: "POST", path: "/api/accounts/{u2}/calendar/discover", body: { baseUrl: "nonsense", username: "a", password: "b" } },
  { method: "POST", path: "/api/accounts/{u2}/calendar/discover", body: { baseUrl: "ftp://x.test", username: "a", password: "b" } },
  { method: "POST", path: "/api/accounts/{u2}/calendar/discover", body: { baseUrl: "https://x.test", username: "a" } },
  { method: "POST", path: "/api/accounts/{u2}/calendar/discover", body: { baseUrl: 5 } },
  // step 9: folders, filters and out-of-office (Sieve), sharing
  { method: "POST", path: "/api/accounts", body: acc9, save: (b) => ({ f9: b.id }), compare: (a) => ({ status: a.status }) },
  { path: "/api/accounts/{f9}/folders", until: synced, compare: (a) => ({ status: a.status, paths: a.body?.map((f) => f.path) }),
    save: (b) => ({ in9: b.find((f) => f.specialUse === "\\Inbox").id, trash9: b.find((f) => f.specialUse === "\\Trash").id, del9: b.find((f) => f.path === "Delad").id }) },
  { method: "POST", path: "/api/accounts/{f9}/folders", body: { name: " Arkiv " }, save: (b) => ({ ark: b.id }) },
  { method: "POST", path: "/api/accounts/{f9}/folders", body: { name: "arkiv" } },
  { method: "POST", path: "/api/accounts/{f9}/folders", body: { name: "2026", parentId: "{ark}" }, save: (b) => ({ ark26: b.id }) },
  { method: "POST", path: "/api/accounts/{f9}/folders", body: { name: "a/b" } },
  { method: "POST", path: "/api/accounts/{f9}/folders", body: { name: "x*" } },
  { method: "POST", path: "/api/accounts/{f9}/folders", body: { name: "  " } },
  { method: "POST", path: "/api/accounts/{f9}/folders", body: { name: "inbox" } },
  { method: "POST", path: "/api/accounts/{f9}/folders", body: { name: ".." } },
  { method: "POST", path: "/api/accounts/{f9}/folders", body: { name: "y".repeat(201) } },
  { method: "POST", path: "/api/accounts/{f9}/folders", body: {} },
  { method: "POST", path: "/api/accounts/{f9}/folders", body: { name: "x", parentId: "abc" } },
  { method: "POST", path: "/api/accounts/{f9}/folders", body: { name: "x", parentId: "999999" } },
  { method: "POST", path: "/api/accounts/{f9}/folders", body: { name: "x", parentId: "{in3}" } },
  { path: "/api/accounts/{f9}/folders", compare: (a) => ({ status: a.status, paths: a.body?.map((f) => f.path) }) },
  { method: "PATCH", path: "/api/folders/{in9}", body: { name: "Post" } },
  { method: "PATCH", path: "/api/folders/{trash9}", body: { name: "Sopor" } },
  { method: "PATCH", path: "/api/folders/{ark}", body: { name: "Arkiv" } },
  { method: "PATCH", path: "/api/folders/{ark}", body: { parentId: "{ark26}" } },
  { method: "PATCH", path: "/api/folders/{ark}", body: { name: null } },
  { method: "PATCH", path: "/api/folders/{ark}", body: { name: "Delad" } },
  // the Sieve service is on another port here: first unreachable (no filters to follow), then set
  { method: "PATCH", path: "/api/folders/{ark}", body: { name: "Arkivet" } },
  { path: "/api/accounts/{f9}/sieve", compare: (a) => ({ status: a.status, available: a.body?.available, connection: a.body?.connection }) },
  { method: "PUT", path: "/api/accounts/{f9}/sieve/connection", body: { port: 0, security: "x" } },
  { method: "PUT", path: "/api/accounts/{f9}/sieve/connection", body: { host: "elsewhere.test", port: 14190, security: "none" } },
  { method: "PUT", path: "/api/accounts/{f9}/sieve/connection", body: { host: "127.0.0.1", port: 14190, security: "none", useImapLogin: false } },
  { method: "PUT", path: "/api/accounts/{f9}/sieve/connection", body: { host: "127.0.0.1", port: 14190, security: "none", useImapLogin: false, username: "{mbox9}" } },
  { method: "PUT", path: "/api/accounts/{f9}/sieve/connection", body: { host: "127.0.0.1", port: 14190, security: "none", useImapLogin: false, username: "{mbox9}", password: "wrong" } },
  { path: "/api/accounts/{f9}/sieve", compare: me9 },
  { method: "PUT", path: "/api/accounts/{f9}/sieve/connection", body: { host: "127.0.0.1", port: 14190, security: "none", useImapLogin: false, username: "{mbox9}", password: "test" } },
  { method: "PUT", path: "/api/accounts/{f9}/sieve/connection", body: { host: "127.0.0.1", port: 14190, security: "none", useImapLogin: false, username: "{mbox9}" } },
  { path: "/api/accounts/{f9}/sieve", compare: me9 },
  { method: "PUT", path: "/api/accounts/{f9}/sieve/connection", body: { host: " 127.0.0.1 ", port: 14190, security: "none" } },
  { path: "/api/accounts/{f9}/sieve", compare: me9 },
  { method: "PUT", path: "/api/accounts/{f9}/sieve/connection", body: { host: "127.0.0.1", port: 14190, security: "none" } },
  { path: "/api/accounts/{f9}/sieve", compare: me9 },
  { path: "/api/accounts/{f9}/sieve/script" },
  { method: "PUT", path: "/api/accounts/{f9}/sieve", body: { rules: [{ id: "x", conditions: [], actions: [{ type: "nope" }] }], vacation: { days: 40 } } },
  { method: "PUT", path: "/api/accounts/{f9}/sieve", body: 5 },
  { method: "PUT", path: "/api/accounts/{f9}/sieve", body: rules9, compare: me9 },
  { path: "/api/accounts/{f9}/sieve", compare: me9 },
  { path: "/api/accounts/{f9}/sieve/script", compare: me9 },
  // renamed: the filter that files into it follows
  { method: "PATCH", path: "/api/folders/{ark}", body: { name: "Arkiv 2" } },
  { path: "/api/accounts/{f9}/sieve", compare: (a) => a.body?.config?.rules?.map((r) => r.actions) },
  { method: "PATCH", path: "/api/folders/{ark26}", body: { name: "2027" } },
  { method: "PATCH", path: "/api/folders/{ark26}", body: { parentId: null } },
  { path: "/api/accounts/{f9}/sieve", compare: (a) => a.body?.config?.rules?.map((r) => r.actions) },
  { method: "PATCH", path: "/api/folders/{ark26}", body: { parentId: "{ark}" } },
  { path: "/api/accounts/{f9}/folders", compare: (a) => ({ status: a.status, paths: a.body?.map((f) => f.path) }) },
  // deleted: first to Trash (the filter still files into the old place), then for good
  { method: "DELETE", path: "/api/folders/{ark}" },
  { method: "DELETE", path: "/api/folders/{ark}" },
  { method: "DELETE", path: "/api/folders/{ark}?permanent=1" },
  { method: "DELETE", path: "/api/folders/{in9}?permanent=1" },
  { method: "DELETE", path: "/api/folders/999999" },
  { path: "/api/accounts/{f9}/folders", compare: (a) => ({ status: a.status, paths: a.body?.map((f) => f.path) }) },
  { method: "POST", path: "/api/accounts/{f9}/sieve/disable" },
  { path: "/api/accounts/{f9}/sieve", compare: me9 },
  { path: "/api/accounts/{nope}/sieve" },
  // sharing "Delad" with u10
  { path: "/api/folders/{del9}/acl", compare: me9 },
  { method: "PUT", path: "/api/folders/{del9}/acl", body: { user: "u10@example.test", access: "read" } },
  { method: "PUT", path: "/api/folders/{del9}/acl", body: { user: " u11@example.test ", access: "write" } },
  { path: "/api/folders/{del9}/acl", compare: me9 },
  { method: "PUT", path: "/api/folders/{del9}/acl", body: { user: "u11@example.test", access: "read" } },
  { method: "PUT", path: "/api/folders/{del9}/acl", body: { user: "{mbox9}", access: "read" } },
  { method: "PUT", path: "/api/folders/{del9}/acl", body: { user: "anyone", access: "read" } },
  { method: "PUT", path: "/api/folders/{del9}/acl", body: { user: "a b", access: "both" } },
  { method: "PUT", path: "/api/folders/{del9}/acl", body: {} },
  { path: "/api/folders/{del9}/acl", compare: me9 },
  { method: "DELETE", path: "/api/folders/{del9}/acl/u10@example.test" },
  { method: "DELETE", path: "/api/folders/{del9}/acl/owner" },
  { path: "/api/folders/{del9}/acl", compare: me9 },
  { path: "/api/folders/{in3}/acl" },
  { path: "/api/folders/999999/acl" },
  { method: "DELETE", path: "/api/accounts/{f9}" },
  // step 10: OpenPGP, S/MIME and trusted certificates
  // ids numbered afresh: the "known" differences above may number a different count of ids in each service
  { run: async () => { for (const st of state.values()) st.ids.clear(); } },
  { method: "POST", path: "/api/accounts", body: acc10, save: (b) => ({ k10: b.id }), compare: (a) => ({ status: a.status }) },
  { path: "/api/accounts/{k10}/folders", until: synced, compare: (a) => ({ status: a.status }), save: (b) => ({ in10: b.find((f) => f.specialUse === "\\Inbox").id }) },
  { path: "/api/folders/{in10}/messages", until: listing(10), save: bySerial },
  { path: "/api/accounts/{k10}/keys", save: (b) => ({ id10: b.identities[0].identityId }) },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: { files: [] } },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: { files: [{ name: "x" }] } },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: keyFile("trasig.asc", "garbage") },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: keyFile("uno.asc", "pgpOwn") },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: { ...keyFile("uno.asc", "pgpOwn"), password: "fel" } },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: { ...keyFile("uno.asc", "pgpOwn"), password: "pw" } },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: keyFile("bo.asc", "pgpBo") },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: keyFile("bo.gpg", "pgpBoBin") },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: keyFile("carol-privat.asc", "pgpCarolPriv") },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: keyFile("uno.p12", "p12") },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: { ...keyFile("uno.p12", "p12"), password: "fel" } },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: { ...keyFile("uno.p12", "p12"), password: "pw" } },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: keyFile("dave.pem", "davePem") },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: keyFile("web.pem", "webPem") },
  { path: "/api/accounts/{k10}/keys" },
  { path: "/api/accounts/{nope}/keys" },
  { path: "/api/accounts/{k10}/security?identityId={id10}&to=bo@example.test" },
  { path: "/api/accounts/{k10}/security?identityId={id10}&to=bo@example.test,carol@example.test" },
  { path: "/api/accounts/{k10}/security?identityId={id10}&to=dave@example.test" },
  { path: "/api/accounts/{k10}/security?to=" },
  // received: signed, encrypted, both, for someone else, a stranger's, a forged sender, a broken one
  ...["s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10"].map((k) => ({ path: `/api/messages/{${k}}`, compare: htmlOnly })),
  { path: "/api/messages/{s2}/attachments/0" },
  { path: "/api/messages/{s6}/attachments/0" },
  { path: "/api/messages/{s3}/attachments/0" },
  { method: "POST", path: "/api/messages/{s5}/security/save-key" },
  { path: "/api/messages/{s5}", compare: htmlOnly },
  { method: "POST", path: "/api/messages/{s1}/security/save-key" },
  { method: "POST", path: "/api/messages/{s2}/security/save-key" },
  { path: "/api/accounts/{k10}/keys" },
  // sent: signed, encrypted with Bcc copies, missing keys, through the outbox
  { method: "POST", path: "/api/accounts/{k10}/send", body: { to: ["bo@example.test"], subject: "x", text: "x", security: { sign: "ja", encrypt: false, protocol: "gpg" } } },
  { method: "POST", path: "/api/accounts/{k10}/send", mail: true, compare: sentOnly, inspect: 1,
    body: { to: ["Bo <bo@example.test>"], subject: "Signerat", text: "Signerat brev.", security: { sign: true, encrypt: false, protocol: "pgp" } } },
  { method: "POST", path: "/api/accounts/{k10}/send", body: { to: ["bo@example.test"], bcc: ["erin@example.test", "carol@example.test"], subject: "x", text: "x",
    security: { sign: true, encrypt: true, protocol: "pgp" } } },
  { method: "POST", path: "/api/accounts/{k10}/keys/import", body: keyFile("carol.asc", "pgpCarol") },
  { method: "POST", path: "/api/accounts/{k10}/send", mail: 2, compare: sentOnly, inspect: 2,
    body: { to: ["bo@example.test"], bcc: ["carol@example.test", "Carol <CAROL@example.test>"], subject: "Hemligt", text: "Bara för er.", security: { sign: true, encrypt: true, protocol: "pgp" } } },
  { method: "POST", path: "/api/accounts/{k10}/send", mail: true, compare: sentOnly, inspect: 1,
    body: { to: ["dave@example.test"], subject: "SMIME", html: "<p>Både och.</p>", security: { sign: true, encrypt: true, protocol: "smime" } } },
  { method: "POST", path: "/api/accounts/{k10}/send", mail: true, compare: sentOnly, inspect: 1,
    body: { to: ["dave@example.test"], cc: ["bo@example.test"], subject: "Bara signerat", text: "x", security: { sign: true, encrypt: false, protocol: "smime" } } },
  { method: "POST", path: "/api/accounts/{k10}/send", body: { to: ["bo@example.test"], subject: "x", text: "x", security: { sign: false, encrypt: true, protocol: "smime" } } },
  { method: "POST", path: "/api/accounts/{k10}/send", body: { to: ["bo@example.test"], bcc: ["carol@example.test"], subject: "Senare", text: "Sedan.", sendAt: new Date(Date.now() + 86_400_000).toISOString(),
    security: { sign: false, encrypt: true, protocol: "pgp" } }, save: (b) => ({ ob10: b.outboxId }) },
  { method: "POST", path: "/api/outbox/{ob10}/send-now", mail: 2, compare: sentOnly, inspect: 2 },
  { path: "/api/outbox", until: (b) => Array.isArray(b) && b.length === 0 },
  // drafts: kept encrypted to your own key, and reopened with encryption on
  { method: "POST", path: "/api/accounts/{k10}/drafts", body: { to: ["bo@example.test"], subject: "Utkast", text: "Hemligt utkast.", security: { encrypt: true, protocol: "pgp" } }, save: (b) => ({ d10: b.uid }) },
  { method: "POST", path: "/api/accounts/{k10}/drafts", body: { to: ["bo@example.test"], subject: "Utkast", text: "x", security: { encrypt: "ja" } } },
  { method: "POST", path: "/api/accounts/{k10}/drafts", body: { to: ["dave@example.test"], subject: "Öppet", text: "Inte hemligt.", security: { encrypt: false, protocol: "smime" } } },
  { method: "POST", path: "/api/accounts/{k10}/drafts", body: { to: ["dave@example.test"], subject: "Smime-utkast", text: "Hemligt.", security: { encrypt: true, protocol: "smime" } } },
  { path: "/api/accounts/{k10}/folders", compare: (a) => ({ status: a.status }), save: (b) => ({ dr10: b.find((f) => f.specialUse === "\\Drafts").id }) },
  { path: "/api/folders/{dr10}/messages", until: listing(3), save: (b) => Object.fromEntries(b.items.map((i) => [`d_${i.subject.toLowerCase().replace(/ö/g, "o").replace(/[ -]/g, "_")}`, i.id])),
    compare: (a) => ({ status: a.status, subjects: a.body?.items?.map((i) => i.subject).sort() }) },
  { path: "/api/messages/{d_utkast}/draft" },
  { path: "/api/messages/{d_oppet}/draft" },
  { path: "/api/messages/{d_smime_utkast}/draft" },
  // a draft's Message-ID is made fresh by each service, and the encrypted draft's size varies by a byte or two
  // (its Date is when each service saved it: a second apart now and then)
  { path: "/api/messages/{d_utkast}", compare: (a) => ({ ...a, body: a.body && { ...a.body, messageId: "(new)", size: "(encrypted)", date: a.body.date && "(time)" } }) },
  // keys removed: the reader can no longer open the message
  { method: "DELETE", path: "/api/keys/{nope}" },
  { path: "/api/accounts/{k10}/keys", save: (b) => ({ ownPgp: b.identities[0].keys.find((k) => k.kind === "pgp").id }) },
  { method: "DELETE", path: "/api/keys/{ownPgp}" },
  { path: "/api/messages/{s2}", compare: htmlOnly },
  // step 11: Nextcloud (connecting, Files, Talk, Tasks and Calendar, Contacts and Teams), against a fake one for each service
  { run: async () => { for (const st of state.values()) st.ids.clear(); } },
  { path: "/api/folders/{lasa}/messages", save: (b) => Object.fromEntries(b.items.map((i) => [i.subject.toLowerCase(), i.id])), compare: (a) => ({ status: a.status }) },
  { path: "/api/nextcloud" },
  { method: "POST", path: "/api/nextcloud/connect" },
  { path: "/api/nextcloud/files" },
  { path: "/api/nextcloud/integrations" },
  { path: "/api/nextcloud/contacts/known?email=asa@example.test" },
  { path: "/api/addressbook/teams" },
  { method: "POST", path: "/api/dav/accounts", body: { useNextcloud: true } },
  { method: "PUT", path: "/api/desktop/nextcloud", body: { url: "{nc}/index.php/apps/files" } },
  { path: "/api/nextcloud" },
  { path: "/api/accounts/{u2}/calendar", compare: davUser },
  { method: "POST", path: "/api/nextcloud/connect/poll", body: { id: "nope" } },
  { method: "POST", path: "/api/nextcloud/connect/poll", body: {} },
  { method: "POST", path: "/api/nextcloud/connect", before: (v) => { ncOf(v).state.evil = true; } },
  { method: "POST", path: "/api/nextcloud/connect", before: (v) => { ncOf(v).state.evil = false; }, save: (b) => ({ flow: b.id }) },
  { method: "POST", path: "/api/nextcloud/connect/poll", body: { id: "{flow}" } },
  { method: "POST", path: "/api/nextcloud/connect/poll", body: { id: "{flow}" }, before: (v) => ncOf(v).approve() },
  { method: "POST", path: "/api/nextcloud/connect/poll", body: { id: "{flow}" } },
  { path: "/api/nextcloud" },
  // its calendars and contacts are connected by themselves
  { path: "/api/dav/accounts", until: (b) => Array.isArray(b) && b.some((a) => a.useNextcloud && a.addressBooks.some((x) => x.contacts > 0)), compare: davUser },
  { method: "POST", path: "/api/dav/accounts", body: { useNextcloud: true } },
  { path: "/api/nextcloud/integrations" },
  { path: "/api/nextcloud/calendars", compare: davUser, save: (b) => ({ ncCal: b[0]?.url }) },
  { path: "/api/nextcloud/calendars?kind=tasks", compare: davUser, save: (b) => ({ ncTasks: b[b.length - 1]?.url }) },
  { method: "POST", path: "/api/accounts/{u2}/calendar/discover", body: { useConnection: true }, compare: davUser },
  // Files
  { path: "/api/nextcloud/files" },
  { path: "/api/nextcloud/files?path=/Documents" },
  { path: "/api/nextcloud/files?path=Documents/../x" },
  { path: "/api/nextcloud/files?path=/Saknas" },
  { method: "POST", path: "/api/nextcloud/files/attach", body: { paths: [] } },
  { method: "POST", path: "/api/nextcloud/files/attach", body: { paths: ["/"] } },
  { method: "POST", path: "/api/nextcloud/files/attach", body: { paths: ["/Saknas.txt"] } },
  { method: "POST", path: "/api/nextcloud/files/attach", body: { paths: ["/Documents/Möte 2026.txt", "Äpple.pdf"] } },
  { method: "POST", path: "/api/messages/{rik}/attachments/all/save-to-nextcloud", body: { folder: "/Documents" } },
  { method: "POST", path: "/api/messages/{rik}/attachments/all/save-to-nextcloud", body: { folder: "Documents/" } },
  { method: "POST", path: "/api/messages/{rik}/attachments/2/save-to-nextcloud", body: {} },
  { method: "POST", path: "/api/messages/{rik}/attachments/9/save-to-nextcloud", body: {} },
  { method: "POST", path: "/api/messages/{rik}/attachments/1/save-to-nextcloud", body: { folder: "/Saknas" } },
  { method: "POST", path: "/api/messages/999999999/attachments/1/save-to-nextcloud", body: {} },
  { path: "/api/nextcloud/files?path=/Documents" },
  // Talk
  { path: "/api/nextcloud/talk/rooms" },
  { method: "POST", path: "/api/nextcloud/talk/meeting", body: { name: "  " } },
  { method: "POST", path: "/api/nextcloud/talk/meeting", body: { name: "Möte", lobby: true } },
  { method: "POST", path: "/api/nextcloud/talk/meeting", body: { name: "Möte", password: "kort" } },
  { method: "POST", path: "/api/nextcloud/talk/meeting", body: { name: " Planering ", password: "hemligt123", lobby: true, start: 1900000000, end: 1900003600, description: "En lång beskrivning som kortas av" }, save: (b) => ({ room: b.token }) },
  { method: "POST", path: "/api/nextcloud/talk/meeting", body: { name: "Intern", public: false, password: "ignoreras" } },
  { path: "/api/nextcloud/talk/meeting/{room}" },
  { path: "/api/nextcloud/talk/meeting/x!x!" },
  { path: "/api/nextcloud/talk/meeting/missing1" },
  { method: "PATCH", path: "/api/nextcloud/talk/meeting/{room}", body: { name: "Planering 2" },
    known: "the reference asks Talk to rename an event's room, which Talk refuses, so the change fails; Brevduva leaves the name (1.0, #32)" },
  { method: "PATCH", path: "/api/nextcloud/talk/meeting/{room}", body: { public: false, lobby: false } },
  { method: "PATCH", path: "/api/nextcloud/talk/meeting/{room}", body: { public: true, password: "kort" } },
  { method: "PATCH", path: "/api/nextcloud/talk/meeting/{room}", body: { lobby: true, start: 1900007200 } },
  { method: "PATCH", path: "/api/nextcloud/talk/meeting/{room}", body: { start: 1.5 } },
  { method: "PATCH", path: "/api/nextcloud/talk/meeting/team5678", body: { name: "x" } },
  { method: "DELETE", path: "/api/nextcloud/talk/meeting/team5678" },
  { method: "DELETE", path: "/api/nextcloud/talk/meeting/{room}" },
  { path: "/api/nextcloud/talk/meeting/{room}" },
  // a message as a task, an event, or into a Talk conversation
  { method: "POST", path: "/api/messages/{lunch}/task", body: { list: "{ncTasks}", title: " Svara Anna ", due: "2026-12-24", note: "Kom ihåg; nu" } },
  { method: "POST", path: "/api/messages/{lunch}/task", body: { list: "http://elsewhere.test/cal/", title: "x" } },
  { method: "POST", path: "/api/messages/{lunch}/task", body: { list: "inte en adress", title: "", due: "24/12" } },
  { method: "POST", path: "/api/messages/{lunch}/event", body: { calendar: "{ncCal}", title: "Lunch", start: "2026-12-11T12:00:00+01:00", end: "2026-12-11T13:00:00.5+01:00", location: " Kafét " } },
  { method: "POST", path: "/api/messages/{lunch}/event", body: { calendar: "{ncCal}", title: "Ledig", allDay: true, start: "2026-12-24", end: "2026-12-26T00:00:00Z" } },
  { method: "POST", path: "/api/messages/{lunch}/event", body: { calendar: "{ncCal}", title: "Bakåt", start: "2026-12-11T13:00:00Z", end: "2026-12-11T12:00:00Z" } },
  { method: "POST", path: "/api/messages/{lunch}/event", body: { calendar: "{ncCal}", title: "x", start: "2026-12-11T13:00Z", end: "2026-12-11" } },
  { method: "POST", path: "/api/messages/{lunch}/talk", body: { token: "gen12345", note: "Titta @bo" } },
  { method: "POST", path: "/api/messages/{lunch}/talk", body: { token: "read0000" } },
  { method: "POST", path: "/api/messages/{lunch}/talk", body: { token: "team5678", includeText: false } },
  { method: "POST", path: "/api/messages/{lunch}/talk", body: { token: "x" } },
  // Contacts and Teams
  { path: "/api/nextcloud/contacts/known?email=ASA@example.test" },
  { path: "/api/nextcloud/contacts/known?email=ny@example.test" },
  { path: "/api/nextcloud/contacts/known" },
  { method: "POST", path: "/api/nextcloud/contacts", body: { email: "inte" } },
  { method: "POST", path: "/api/nextcloud/contacts", body: { name: "Åsa", email: "asa@example.test" } },
  { method: "POST", path: "/api/nextcloud/contacts", body: { name: " Nils  Nilsson Ny ", email: "Ny@Example.test" } },
  { path: "/api/nextcloud/contacts/known?email=ny@example.test" },
  { path: "/api/addressbook/teams" },
  // another way in, out again, and an app password taken back in Nextcloud
  { method: "POST", path: "/api/nextcloud/connect-password", body: { username: "anna", password: "fel" } },
  { method: "POST", path: "/api/nextcloud/connect-password", body: { username: "", password: "x" } },
  { method: "POST", path: "/api/nextcloud/connect-password", body: { username: "anna", password: "pasted-pw-1" } },
  { path: "/api/nextcloud" },
  { method: "DELETE", path: "/api/nextcloud" },
  { path: "/api/nextcloud" },
  { path: "/api/dav/accounts", compare: davUser },
  { method: "POST", path: "/api/nextcloud/connect-password", body: { username: "anna", password: "pasted-pw-1" } },
  { method: "POST", path: "/api/nextcloud/connect-password", body: { username: "anna", password: "app-pw-1" } },
  { path: "/api/dav/accounts", until: (b) => Array.isArray(b) && b.some((a) => a.useNextcloud && a.addressBooks.some((x) => x.contacts > 0)), compare: davUser },
  { path: "/api/nextcloud", before: (v) => { ncOf(v).state.passwords.delete("app-pw-1"); } },
  { path: "/api/nextcloud/files" },
  { method: "DELETE", path: "/api/desktop/nextcloud" },
  { path: "/api/nextcloud" },
  { path: "/api/dav/accounts", compare: davUser },
  { run: async () => {
    // keys sorted: each service writes a request body's keys in its own order
    const sorted = (v) => (Array.isArray(v) ? v.map(sorted) : v && typeof v === "object" ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, sorted(v[k])])) : v);
    const b = JSON.stringify(sorted(ncs[0].state.written)).replace(/dav[12]/g, "(user)");
    const a = reference.written;
    if (a !== b) failed++;
    console.log(`${a === b ? "same" : "DIFFERENT"}  what each service wrote to its Nextcloud${a === b ? "" : `\n  reference: ${a}\n  Brevduva:  ${b}`}`);
    if (a === b && process.env.SHOW === "written") console.log(`  both:   ${a}`);
  } },
  { method: "DELETE", path: "/api/accounts/{k10}" },
  { method: "DELETE", path: "/api/accounts/{u2}" },
  { path: "/api/accounts/{u2}/folders" },
  { path: "/api/idle", until: (b) => Array.isArray(b) && b.length === 0 },
];
/** Brevduva's answer without what it added after the reference answers were recorded: 1.1.2, an event's time zone
 * and reminder; 1.2, an event's repeat rule and free/busy transparency, the outbox's retries, the encryption hints (a
 * key's backup, where a recipient's key came from, the composer's suggestion), how new mail is watched (`mode`), what a
 * calendar holds (`events`, `tasks`), the Sieve server's extensions (`extensions`, and `body` when it is a yes/no) and
 * 1.5's several Nextclouds (`connections`, `accounts` set to one, a calendar's `nextcloudId`) and 1.6's calendar
 * subscriptions and sharing (a calendar's `subscription`, `canShare`, `canPublish`). Only taken out of
 * Brevduva's side: if the reference ever has one of these, the answers still differ. */
const NEWER_FIELDS = new Set([
  "timeZone", "reminder", "rrule", "transparent", "retry", "attempts",
  "hasBackup", "pgpFrom", "pgpStale", "pgpUnverified", "looking", "suggest", "autoEncrypt",
  "mode", "extensions", "connections", "accounts", "nextcloudId", "subscription", "canShare", "canPublish",
]);
/** Only inside a calendar (what it holds): `events` and `tasks` are other things elsewhere. */
const NEWER_CALENDAR_FIELDS = new Set(["events", "tasks"]);
/** 1.2 writes a calendar's colour to its server; the reference kept it here only, so once a colour was set (below) the server's
 * listing differs by design and the calendars' colours are left out on both sides. */
let colourWritten = false;
const noCalendarColour = (v, key) => Array.isArray(v) ? v.map((x) => noCalendarColour(x, key))
  : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, key === "calendars" && k === "color" ? "(colour)" : noCalendarColour(x, k)]))
  : v;
const newer = (v, key) => Array.isArray(v) ? v.map((x) => newer(x, key))
  : v && typeof v === "object" ? Object.fromEntries(Object.entries(v)
    .filter(([k, x]) => !NEWER_FIELDS.has(k) && !(k === "body" && typeof x === "boolean") && !(key === "calendars" && NEWER_CALENDAR_FIELDS.has(k)))
    .map(([k, x]) => [k, newer(x, k)]))
  : v;
/** A contact's photo: the reference has it on one card, 1.2 on the list too. Left out on both sides. */
const noPhoto = (v) => Array.isArray(v) ? v.map(noPhoto)
  : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).filter(([k]) => k !== "photo").map(([k, x]) => [k, noPhoto(x)]))
  : v;
let failed = 0;
// The reference answers, in the order of the checks: each with how many ids had been numbered by then (where that
// drifts, the answers after it can't match), what was written to the Nextcloud, and the date the recording called a
// day ago
const reference = JSON.parse(readFileSync(REFERENCE, "utf8"));
let at = 0, drifted = false;
/**
 * An answer as kept (JSON: no undefined), with its UIDs numbered by first appearance in it and the day-old date of this
 * run (or the recording's) named. The UIDs the mail server gives go on rising from run to run (the test mailboxes are
 * emptied, not made anew), so a recorded one is never seen again.
 */
function settled(v, dayAgo) {
  const seen = new Map();
  // (a UID is one folder's: in a list of several folders' messages, each says which)
  const walk = (x, key, folder = "") => {
    if (key === "uid" && (typeof x === "string" ? /^\d+$/.test(x) : Number.isInteger(x) && x > 0)) {
      const k = `${folder}:${x}`;
      if (!seen.has(k)) seen.set(k, `(uid ${seen.size + 1})`);
      return seen.get(k);
    }
    if (x === dayAgo) return "(a day ago)";
    if (Array.isArray(x)) return x.map((y) => walk(y));
    if (x && typeof x === "object") return Object.fromEntries(Object.entries(x).map(([k, y]) => [k, walk(y, k, x.folderId ?? "")]));
    return x;
  };
  return walk(v === undefined ? undefined : JSON.parse(JSON.stringify(v)));
}
const state = new Map([[rust, { ids: new Map(), vars: { who: "rust", mbox9: "u08@example.test", nope: "00000000-0000-4000-8000-000000000000", mbox: "u06@example.test", pport: 11206, davuser: "dav2", mbox10: "u42@example.test", nc: "http://127.0.0.1:18602" } }]]);
try {
  for (const c of checks) {
    if (c.run) { await c.run(); continue; }
    const { method = "GET", path, body, save, compare = (x) => x, token = "ok", until, known, mail, upload, before } = Array.isArray(c) ? { path: c[0], token: c[1] } : c;
    const label = `${method} ${path}${body ? ` ${JSON.stringify(body).slice(0, 70)}` : ""}${token === "ok" ? "" : ` (token: ${token})`}`;
    const answers = [];
    const r = reference.answers[at++];
    if (r?.label !== label) throw new Error(`the reference answers are for other checks: ${JSON.stringify(r?.label)} where this run asks ${label}`);
    answers.push(r.answer);
    for (const svc of [rust]) {
      const st = state.get(svc);
      if (before) await before(st.vars);
      const fill = (s) => s.replace(/\{(\w+)\}/g, (_, k) => st.vars[k] ?? `{${k}}`);
      const filled = body === undefined ? undefined
        : JSON.parse(fill(JSON.stringify(body).replace(/"\{(\w+)\}"/g, (m, k) => (typeof st.vars[k] === "number" ? String(st.vars[k]) : m))));
      if (mail) await fetch(`${MAILPIT}/api/v1/messages`, { method: "DELETE" });
      let a = await ask(svc, fill(path), token, method, filled, upload);
      // a sync runs in the background: ask again until it is done (at most 30 seconds)
      for (let i = 0; until && !until(a.body, st.vars) && i < 150; i++) {
        await new Promise((r) => setTimeout(r, 200));
        a = await ask(svc, fill(path), token, method, filled, upload);
      }
      if (save && a.status < 300) Object.assign(st.vars, save(a.body, st.vars));
      // what reached the mail server (Mailpit, the test stack's catch-all), as Mailpit reads it
      if (mail) a = { ...a, mail: await caught(mail === true ? 1 : mail) };
      // and opened by the judge (judge/, with every party's keys)
      if (c.inspect) a = { ...a, judged: await judged(c.inspect) };
      const own = noPhoto(svc === rust ? newer(a) : a);
      // only what is compared is numbered: ids in what a check leaves out (a list it only asks the status of) would
      // otherwise count, and the reference saw those lists in a mailbox shared with another service
      answers.push(strip(compare(colourWritten ? noCalendarColour(own) : own), st.ids));
    }
    if (state.get(rust).ids.size !== r.ids && !drifted) {
      drifted = true;
      console.log(`numbering drifts at ${label}: ${r.ids} ids in the reference by now, ${state.get(rust).ids.size} here`);
    }
    const [a, b] = answers.map((x, i) => settled(x, i === 0 ? reference.dayAgo : DAY_AGO));
    const same = isDeepStrictEqual(a, b);
    if (!same && known) {
      console.log(`known     ${method} ${path}: ${known}`);
      continue;
    }
    if (!same) failed++;
    console.log(`${same ? "same" : "DIFFERENT"}  ${label}${same ? "" : `\n  reference: ${JSON.stringify(a)}\n  Brevduva:  ${JSON.stringify(b)}`}`);
    // SHOW=<text>: print the (matching) answer of checks whose label contains it
    if (same && process.env.SHOW && label.includes(process.env.SHOW)) console.log(`  both:   ${String(JSON.stringify(a)).slice(0, Number(process.env.SHOW_CHARS) || 600)}`);
  }
} finally {
  for (const p of proxies) await p.down().catch(() => {});
  for (const n of ncs) await n.close().catch(() => {});
  // Ctrl-C's signal: the service stops cleanly on it, so a coverage build (CI's coverage job) writes what it recorded
  if (rust.child.exitCode === null) {
    rust.child.kill("SIGINT");
    await new Promise((done) => {
      const late = setTimeout(() => { rust.child.kill(); done(); }, 15_000);
      rust.child.once("exit", () => { clearTimeout(late); done(); });
    });
  }
  rmSync(data, { recursive: true, force: true });
}
const asked = checks.filter((c) => !c.run).length;
if (at !== reference.answers.length) { failed++; console.log(`${reference.answers.length - at} reference answers were not asked for`); }
console.log(failed ? `${failed} of ${asked} answers differ` : `all ${asked} answers are the same`);
process.exit(failed ? 1 : 0);
