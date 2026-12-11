// Fills a data folder with a big mailbox for the webview spike's heavy-screen tests (docs/webview-spike.md), without
// Docker or a mail server: 50,000 messages over three years in the Inbox, a few other folders, and one heavy HTML
// newsletter at the top with its body cached, so the reader opens it without a server. It uses NCMail's own code (read
// only) for the schema, the encryption and the body cache, so the service reads the data as its own.
//
//   node legacy/build.mjs && node legacy/dist/seed.mjs <data folder> [messages]
//
// The account points at a closed port (127.0.0.1:9), so syncing fails quietly and never touches the seeded mail. The
// folder layout and key file suit both shells: the spike (BREVDUVA_SPIKE_DATA=<folder>) and Electron in development
// (BREVDUVA_DATA_ROOT=<parent>, with the folder named "Brevduva (development)").
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Postgres } from "../../src/postgres.ts";

const root = process.env.BREVDUVA_ROOT ?? join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const DATA = process.argv[2];
const COUNT = Number(process.argv[3] ?? 50_000);
if (!DATA) { console.error("usage: seed.mjs <data folder> [messages]"); process.exit(2); }
mkdirSync(join(DATA, "run"), { recursive: true });
mkdirSync(join(DATA, "logs"), { recursive: true }); // PostgreSQL on Windows writes its log there

const keyFile = join(DATA, "secret-key");
if (!existsSync(keyFile)) writeFileSync(keyFile, randomBytes(32).toString("base64"), { mode: 0o600 });
const require = createRequire(join(root, "package.json"));
const binDir = join(dirname(require.resolve(`@embedded-postgres/${process.platform === "win32" ? "windows" : process.platform}-${process.arch}`)), "..", "native", "bin");
const socketDir = Buffer.byteLength(join(DATA, "run", ".s.PGSQL.5432")) < 100 ? join(DATA, "run") : join(tmpdir(), `brevduva-seed-${process.getuid?.()}`);
const pg = new Postgres({ binDir, dataDir: join(DATA, "postgres"), socketDir, log: () => {} });

/**
 * A busy calendar, cached as if synced from a CalDAV server (the server is a closed port, so the cache is what shows):
 * this week has 60 overlapping events a weekday and a few all-day ones, and the weeks around it 40 a weekday, about
 * 2,800 in all, for the week, month and day views. Stored as storeObject() in dav/routes.ts stores them.
 */
async function seedCalendar(pool, encrypt, seal) {
  const { rows: [acct] } = await pool.query(
    "insert into dav_accounts (owner, name, base_url, username, password_enc) values ('', 'Bench calendars', 'http://127.0.0.1:9/', 'bench', $1) returning id",
    [encrypt("not-a-real-password")]);
  const cals = [];
  for (const [name, color] of [["Work", "#2563eb"], ["Team", "#16a34a"], ["Personal", "#db2777"]]) {
    cals.push((await pool.query(
      `insert into dav_collections (dav_account_id, kind, url, name, color, synced_at, calendar_synced_at)
       values ($1, 'calendar', $2, $3, $4, now(), now()) returning id`, [acct.id, `http://127.0.0.1:9/cal/${name.toLowerCase()}/`, name, color])).rows[0].id);
  }
  const ical = (d) => d.toISOString().replace(/[-:]/g, "").replace(/\.\d{3}/, "");
  const titles = ["Standup", "1:1 with Anna", "Design review", "Sprint planning", "Customer call", "Lunch", "Focus time", "Interview",
    "Architecture sync", "Retro", "Budget review", "Coffee with Erik", "Release check", "Support rotation", "All hands", "Demo prep"];
  const monday = new Date(); monday.setHours(0, 0, 0, 0); monday.setDate(monday.getDate() - ((monday.getDay() + 6) % 7));
  const objects = [];
  let n = 0;
  for (let week = -6; week <= 6; week++) {
    for (let day = 0; day < 5; day++) {
      const date = new Date(monday); date.setDate(monday.getDate() + week * 7 + day);
      const perDay = week === 0 ? 60 : 40;
      for (let k = 0; k < perDay; k++, n++) {
        const start = new Date(date); start.setHours(8, ((n * 37) % 20) * 30); // between 08:00 and 17:30
        const end = new Date(start.getTime() + (30 + ((n * 13) % 4) * 30) * 60_000);
        objects.push({ start, end, allDay: false, title: titles[n % titles.length], cal: cals[n % 3] });
      }
      if (week === 0 && day % 2 === 0) {
        const end = new Date(date); end.setDate(date.getDate() + 1);
        objects.push({ start: date, end, allDay: true, title: "Conference", cal: cals[2] });
      }
    }
  }
  for (const [i, o] of objects.entries()) {
    const url = `http://127.0.0.1:9/cal/seed-${i}.ics`;
    const when = o.allDay
      ? `DTSTART;VALUE=DATE:${ical(o.start).slice(0, 8)}\r\nDTEND;VALUE=DATE:${ical(o.end).slice(0, 8)}`
      : `DTSTART:${ical(o.start)}\r\nDTEND:${ical(o.end)}`;
    const data = `BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Brevduva//seed//EN\r\nBEGIN:VEVENT\r\nUID:seed-${i}@example.org\r\nDTSTAMP:${ical(new Date())}\r\n${when}\r\nSUMMARY:${o.title}\r\nLOCATION:Room ${1 + (i % 9)}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n`;
    await pool.query("insert into dav_objects (collection_id, url, etag, sealed, starts_at, ends_at) values ($1, $2, $3, $4, $5, $6)",
      [o.cal, url, `"seed-${i}"`, seal("dav", data, url), o.start, o.end]);
  }
  console.log(`${objects.length} calendar events, ${objects.filter((o) => o.start >= monday && o.start < new Date(monday.getTime() + 7 * 86400_000)).length} of them this week`);
}

// NCMail's modules keep pools of their own; their idle connections end with this error when PostgreSQL stops at the end
process.on("uncaughtException", (e) => { if (e?.code === "57P01") return; console.error(e); process.exit(1); });
await pg.init();
await pg.start();
try {
  await pg.ensureDatabase("ncmail");
  process.env.DATABASE_URL = pg.url("ncmail");
  process.env.SECRET_KEY = readFileSync(keyFile, "utf8").trim();
  // NCMail's modules read the environment when they load
  const { pool, migrate } = await import("../../ncmail/apps/api/src/db.ts");
  const { encrypt, seal } = await import("../../ncmail/apps/api/src/crypto.ts");
  const { parseSource, safeHtml } = await import("../../ncmail/apps/api/src/content.ts");
  // storeBody() in bodies.ts, which can't be bundled (its imports read a package.json beside them): the same three steps
  const storeBody = async (id, cache) => {
    const body = { ...cache, ...(cache.html ? { safe: safeHtml(cache.html) } : {}) };
    await pool.query("insert into message_bodies (message_id, headers, sealed) values ($1, $2, $3) on conflict (message_id) do nothing",
      [id, JSON.stringify({ v: cache.headers?.v }), seal("body", JSON.stringify(body), String(id))]);
  };
  pool.on("error", () => {}); // idle connections end when PostgreSQL stops at the end
  await migrate();

  if ((await pool.query("select 1 from accounts where email = 'bench@example.org'")).rows.length) {
    console.log("already seeded"); await pool.end(); process.exit(0);
  }
  const pw = encrypt("not-a-real-password");
  const { rows: [acct] } = await pool.query(
    `insert into accounts (name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
       smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc)
     values ('Bench', 'bench@example.org', '127.0.0.1', 9, 'none', 'bench', $1, '127.0.0.1', 9, 'none', 'bench', $1) returning id`, [pw]);
  const folder = async (path, special, total, unseen) => (await pool.query(
    `insert into folders (account_id, path, name, delimiter, special_use, uidvalidity, uidnext, total, unseen, last_synced_at, status_checked_at)
     values ($1, $2, $2, '/', $3, 1, $4 + 1, $4, $5, now(), now()) returning id`, [acct.id, path, special, total, unseen])).rows[0].id;
  const unseen = Math.round(COUNT * 0.04);
  const inbox = await folder("INBOX", "\\Inbox", COUNT, unseen); // as the sync marks it
  for (const [p, s] of [["Sent", "\\Sent"], ["Drafts", "\\Drafts"], ["Archive", "\\Archive"], ["Trash", "\\Trash"], ["Junk", "\\Junk"]]) await folder(p, s, 0, 0);

  // the messages, in SQL: names, subjects and dates vary; 4% unread, 3% starred, 10% with attachments; replies share threads
  const t0 = Date.now();
  await pool.query(`
    with names(n) as (select unnest(array['Anna Svensson','Erik Lindqvist','Maria Johansson','Lars Nilsson','Sofia Berg',
           'Oskar Holm','Elin Ek','Johan Sandberg','Karin Lund','Nils Wikström','GitHub','Nextcloud','The Weekly Digest',
           'Calendar','Jira','Linnea Ahlberg','Pelle Svanslös','Ingrid Dahl'])),
         subjects(s) as (select unnest(array['Lunch on Friday?','Re: Quarterly report','Invoice #%s','Your pull request #%s was merged',
           'Meeting notes from Tuesday','Re: Re: Holiday plans','Build failed on main (%s)','Welcome to the team!',
           'Weekly digest: 12 new posts','Updated: Design review','Fwd: Contract draft v%s','Question about the API',
           'Your order has shipped','Re: Slides for the conference','Reminder: dentist at 14:00','Photos from the weekend']))
    insert into messages (folder_id, uid, message_id, subject, base_subject, from_name, from_addr, to_addrs, date, flags, size,
                          has_attachments, thread_id, search_text)
    select $1, g, '<seed-' || g || '@example.org>', subj, null, nm, lower(replace(nm, ' ', '.')) || '@example.org',
           '[{"name":"Bench","address":"bench@example.org"}]'::jsonb,
           now() - make_interval(secs => ($2 - g) * (3 * 365 * 86400.0 / $2)),
           array_remove(array[case when g > $2 - $3 or g % 97 = 0 then null else '\\Seen' end, case when g % 33 = 0 then '\\Flagged' end], null),
           2000 + (g::bigint * 7919) % 90000, g % 10 = 0, nextval('thread_seq'),
           lower(subj || ' ' || nm)
    from generate_series(1, $2) g,
         lateral (select n as nm from names offset (g * 7) % 18 limit 1) a,
         lateral (select format(s, g) as subj from subjects offset (g * 13) % 16 limit 1) b`, [inbox, COUNT, unseen]);
  console.log(`${COUNT} messages in ${((Date.now() - t0) / 1000).toFixed(1)} s`);

  // the heavy newsletter at the top: a long table layout with inline styles, as marketing mail is
  const rows = Array.from({ length: 400 }, (_, i) => `
    <tr><td style="padding:16px 24px;border-bottom:1px solid #e5e7eb;font-family:Helvetica,Arial,sans-serif">
      <table role="presentation" width="100%" cellpadding="0" cellspacing="0"><tr>
        <td width="120" valign="top"><div style="width:112px;height:80px;border-radius:8px;background:linear-gradient(135deg,hsl(${(i * 37) % 360} 70% 60%),hsl(${(i * 37 + 60) % 360} 70% 45%))"></div></td>
        <td valign="top" style="padding-left:16px">
          <h2 style="margin:0 0 6px;font-size:18px;color:#111827">Story ${i + 1}: what changed this week in item ${i + 1}</h2>
          <p style="margin:0 0 8px;font-size:14px;line-height:1.5;color:#4b5563">${"Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. ".repeat(3)}</p>
          <a href="https://example.org/story/${i + 1}" style="display:inline-block;padding:8px 14px;border-radius:6px;background:#2563eb;color:#fff;text-decoration:none;font-size:13px">Read more</a>
        </td></tr></table></td></tr>`).join("");
  const html = `<!doctype html><html><body style="margin:0;background:#f3f4f6"><center><table role="presentation" width="640" cellpadding="0" cellspacing="0" style="background:#fff">
    <tr><td style="padding:32px 24px;background:#111827;color:#fff;font:700 28px Helvetica,Arial,sans-serif">The Weekly Digest</td></tr>${rows}
    <tr><td style="padding:24px;font:12px Helvetica,Arial,sans-serif;color:#9ca3af">You get this because you signed up. <a href="https://example.org/unsubscribe">Unsubscribe</a></td></tr>
    </table></center></body></html>`;
  const date = new Date();
  const source = Buffer.from([
    "From: The Weekly Digest <digest@example.org>", "To: Bench <bench@example.org>", "Subject: The Weekly Digest: 400 stories this week",
    `Date: ${date.toUTCString()}`, "Message-ID: <seed-newsletter@example.org>", "MIME-Version: 1.0",
    "Content-Type: text/html; charset=utf-8", "Content-Transfer-Encoding: 8bit", "", html].join("\r\n"));
  const { rows: [nl] } = await pool.query(
    `insert into messages (folder_id, uid, message_id, subject, from_name, from_addr, to_addrs, date, flags, size, thread_id, search_text)
     values ($1, $2, '<seed-newsletter@example.org>', 'The Weekly Digest: 400 stories this week', 'The Weekly Digest', 'digest@example.org',
       '[{"name":"Bench","address":"bench@example.org"}]', $3, '{}', $4, nextval('thread_seq'), 'the weekly digest: 400 stories this week the weekly digest')
     returning id`, [inbox, COUNT + 1, date, source.length]);
  const parsed = await parseSource(source);
  await storeBody(String(nl.id), parsed.cache);
  await pool.query("update folders set total = total + 1, unseen = unseen + 1, uidnext = uidnext + 1 where id = $1", [inbox]);
  await seedCalendar(pool, encrypt, seal);
  await pool.query("analyze messages");
  console.log(`the newsletter (${Math.round(source.length / 1024)} KB) is message ${nl.id}`);
  await pool.end();
} catch (e) {
  console.error(`seeding failed: ${e?.stack ?? e}`);
  process.exitCode = 1;
} finally {
  await pg.stop();
}
