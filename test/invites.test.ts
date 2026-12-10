// The invitation changes to the service (scripts/invites.mjs): every one is found, and events.ts so changed writes the
// people invited as ATTENDEE lines with you as ORGANIZER, keeps their answers on a change, and takes them out again.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, mkdtempSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { INVITES } from "../scripts/invites.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const src = join(root, "ncmail", "apps", "api", "src");

test("every change is found in the service", () => {
  for (const r of INVITES) assert.ok(readFileSync(join(src, r.file), "utf8").replace(/\r\n/g, "\n").includes(r.from), `${r.file}: ${r.from.slice(0, 60)}`);
});

test("an event's attendees and organizer", async () => {
  const dir = mkdtempSync(join(root, "node_modules", ".invites-")), out = join(dir, "events.mjs");
  await build({
    entryPoints: [join(src, "dav", "events.ts")], outfile: out, bundle: true, platform: "node", format: "esm", logLevel: "silent",
    plugins: [{ name: "invites", setup(b) {
      b.onLoad({ filter: /dav[\\/]events\.ts$/ }, (a) => {
        let s = readFileSync(a.path, "utf8").replace(/\r\n/g, "\n");
        for (const r of INVITES.filter((r) => r.file === "dav/events.ts")) s = s.replaceAll(r.from, r.to);
        return { contents: s, loader: "ts" };
      });
    } }],
  });
  const ev = await import(out);
  rmSync(dir, { recursive: true });
  const lines = (ics: string) => ics.replace(/\r\n /g, "").split(/\r?\n/);
  const f = { title: "Planning", start: "2026-12-14T09:00:00.000Z", end: "2026-12-14T10:00:00.000Z", allDay: false };

  let ics = ev.newObject("u1", { ...f, attendees: [{ email: "ann@example.org", name: "Ann" }, { email: "bo@example.org" }], organizer: "me@example.org" });
  assert.ok(lines(ics).some((l) => /^ORGANIZER:mailto:me@example.org$/.test(l)));
  const ann = lines(ics).find((l) => l.startsWith("ATTENDEE") && l.includes("ann@example.org"))!;
  assert.match(ann, /CN=Ann/); assert.match(ann, /PARTSTAT=NEEDS-ACTION/); assert.match(ann, /RSVP=TRUE/);
  assert.equal(lines(ics).filter((l) => l.startsWith("ATTENDEE")).length, 2);

  // Ann accepted; Bo is taken off, Cy added: Ann keeps her answer
  ics = ics.replace("PARTSTAT=NEEDS-ACTION;RSVP=TRUE;CN=Ann", "PARTSTAT=ACCEPTED;CN=Ann").replace(/CN=Ann;([^:]*)PARTSTAT=NEEDS-ACTION/, "CN=Ann;$1PARTSTAT=ACCEPTED");
  const before = lines(ics).find((l) => l.includes("ann@example.org"))!;
  ics = ev.update(ics, "", "series", { attendees: [{ email: "ANN@example.org" }, { email: "cy@example.org" }], organizer: "other@example.org" });
  const att = lines(ics).filter((l) => l.startsWith("ATTENDEE"));
  assert.equal(att.length, 2);
  assert.equal(att.find((l) => l.includes("ann@example.org")), before);
  assert.ok(att.some((l) => l.includes("cy@example.org")) && !att.some((l) => l.includes("bo@example.org")));
  assert.ok(lines(ics).some((l) => l === "ORGANIZER:mailto:me@example.org"), "the organizer stays as it was");
  assert.ok(lines(ics).some((l) => l === "SEQUENCE:1"));

  // a change that doesn't name them leaves them; an empty list takes them and the organizer out
  ics = ev.update(ics, "", "series", { title: "Planning 2" });
  assert.equal(lines(ics).filter((l) => l.startsWith("ATTENDEE")).length, 2);
  ics = ev.update(ics, "", "series", { attendees: [] });
  assert.ok(!lines(ics).some((l) => l.startsWith("ATTENDEE") || l.startsWith("ORGANIZER")));

  // without anyone invited, no organizer
  assert.ok(!lines(ev.newObject("u2", { ...f, organizer: "me@example.org" })).some((l) => l.startsWith("ORGANIZER")));
});
