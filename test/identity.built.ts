// The built service (pnpm build first) names itself Brevduva where NCMail's names itself, and its invitation changes are
// in (scripts/build.mjs, scripts/invites.mjs). Run: pnpm test:built
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const service = readFileSync(join(import.meta.dirname, "..", "dist", "service", "server.mjs"), "utf8");

test("the service names itself Brevduva to mail servers and web sites, not NCMail", () => {
  assert.match(service, /clientInfo: \{ name: "Brevduva",/); // the IMAP ID command
  assert.match(service, /"support-url": "https:\/\/github\.com\/martindahlswe\/brevduva\/issues"/);
  assert.equal(service.match(/"user-agent": "Brevduva\/\d+\.\d+\.\d+"/g)?.length, 2); // calendars and contacts; one-click unsubscribe
  assert.match(service, /"user-agent": "Brevduva" \}/); // the Nextcloud login flow, which names the app password after it
  assert.match(service, /"-\/\/Brevduva\/\/Brevduva\/\/EN"/); // PRODID of the events it writes
  assert.match(service, /"PRODID:-\/\/Brevduva\/\/EN"/);
  assert.match(service, /\?\? "Brevduva"/); // Reporting-UA of read receipts
  assert.doesNotMatch(service, /name: "NCMail"|"user-agent": "(NCMail|Mail)"|\/\/NCMail\/\/|\?\? "NCMail"/);
});

test("the service takes the app's token in Brevduva's header", () => {
  assert.match(service, /req\.headers\["x-brevduva-desktop"\]/);
  assert.doesNotMatch(service, /x-ncmail-desktop/);
});

test("the service takes the people invited to an event", () => {
  assert.match(service, /function setAttendees\(/);
  assert.match(service, /async function organizerOf\(/);
});
