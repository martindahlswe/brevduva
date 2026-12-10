/**
 * Meeting invitations: the service takes the people invited to an event (attendees) and writes them into it as RFC 5545
 * ATTENDEE lines, with you as its ORGANIZER, as Nextcloud's own calendar does; a server with scheduling (RFC 6638, as
 * Nextcloud's) then emails each of them the invitation, and later the changes and the cancellation. Changes to the
 * service's source while bundling (scripts/build.mjs), each of which must be found, so a change in it stops the build.
 */
export const INVITES = [
  // the fields an event is written from
  { file: "dav/events.ts", from: "export interface EventFields { title?: string;",
    to: "export interface EventFields { attendees?: { email: string; name?: string }[]; organizer?: string | null; title?: string;" },
  // written with the rest: the list given replaces the one there, keeping each person's answer
  { file: "dav/events.ts", from: "  if (timesChanged(comp, f)) setTimes(comp, f.start!, f.end!, !!f.allDay);\n}",
    to: "  if (timesChanged(comp, f)) setTimes(comp, f.start!, f.end!, !!f.allDay);\n  if (f.attendees) setAttendees(comp, f.attendees, f.organizer ?? null);\n}\n" + `
function setAttendees(comp: any, people: { email: string; name?: string }[], organizer: string | null) {
  const key = (p: any) => String(p.getFirstValue() ?? "").replace(/^mailto:/i, "").trim().toLowerCase();
  const want = new Map(people.map((p) => [p.email.trim().toLowerCase(), p]));
  const had = new Set<string>();
  for (const p of comp.getAllProperties("attendee")) {
    const k = key(p);
    if (!want.has(k) || had.has(k)) comp.removeProperty(p); else had.add(k);
  }
  for (const [k, who] of want) {
    if (had.has(k)) continue;
    const p = new ICAL.Property("attendee");
    p.setValue("mailto:" + who.email.trim());
    if (who.name?.trim()) p.setParameter("cn", who.name.trim());
    p.setParameter("cutype", "INDIVIDUAL");
    p.setParameter("role", "REQ-PARTICIPANT");
    p.setParameter("partstat", "NEEDS-ACTION");
    p.setParameter("rsvp", "TRUE");
    comp.addProperty(p);
  }
  if (!want.size) { comp.removeAllProperties("organizer"); return; }
  if (!comp.hasProperty("organizer") && organizer) comp.updatePropertyWithValue("organizer", "mailto:" + organizer);
}` },
  // the request
  { file: "dav/routes.ts", from: `  repeat: z.enum(["none", "daily", "weekly", "monthly", "yearly"]).optional(),\n});`,
    to: `  repeat: z.enum(["none", "daily", "weekly", "monthly", "yearly"]).optional(),\n  attendees: z.array(z.object({ email: z.string().trim().email().max(320), name: z.string().max(200).optional() })).max(200).optional(),\n});` + `
/**
 * You, as the organizer of an event you invite people to: the address your calendar server knows you by (the principal's
 * calendar-user-address-set, RFC 6638), so it sends the invitations; else your own address.
 */
async function organizerOf(f: { attendees?: unknown[] }, cal: any, owner: string): Promise<string | null> {
  if (!f.attendees?.length) return null;
  const me = await myAddresses(owner, [cal.account.username]);
  try {
    const c = await creds(cal.account);
    const ask = (url: string, prop: string) => withinWait(davRequest(c, url, { method: "PROPFIND", headers: { depth: "0", "content-type": "application/xml; charset=utf-8" },
      body: \`<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop>\${prop}</d:prop></d:propfind>\` }));
    const r = await ask(cal.url, "<d:current-user-principal/>");
    const href = /current-user-principal[^>]*>\\s*<[^>]*href[^>]*>([^<]+)</i.exec(await r.text())?.[1]?.trim();
    const principal = href ? new URL(href, r.url) : null;
    if (principal && principal.origin === new URL(cal.url).origin) {
      const x = await (await ask(principal.toString(), "<c:calendar-user-address-set/>")).text();
      const mails = [...x.matchAll(/<[^>]*href[^>]*>\\s*mailto:([^<\\s]+)\\s*</gi)].map((m) => decodeURIComponent(m[1]!));
      if (mails.length) return mails.find((m) => me.includes(m.toLowerCase())) ?? mails[0]!;
    }
  } catch { /* offline, or a server without scheduling: your own address */ }
  return me[0] ?? null;
}` },
  { file: "dav/routes.ts", from: "newObject(uid, toFields(b))", to: "newObject(uid, { ...toFields(b), organizer: await organizerOf(b, cal, req.owner) })" },
  { file: "dav/routes.ts", from: "update(t.obj.data, t.rid, b.scope, toFields(b), b.occurrenceStart)", to: "update(t.obj.data, t.rid, b.scope, { ...toFields(b), organizer: await organizerOf(b, t.cal, req.owner) }, b.occurrenceStart)" },
  { file: "dav/routes.ts", from: `import { addressbookMultiget, addressbookQuery, davUrl,`, to: `import { davRequest } from "./client.ts";\nimport { addressbookMultiget, addressbookQuery, davUrl,` },
];
