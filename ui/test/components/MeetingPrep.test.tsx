// "Before this meeting" (ui/src/MeetingPrep.tsx): what it asks of the service, a brief made before shown at once,
// Prepare, the sources opening their message, and when nothing is offered.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { MeetingPrep, prepFits, prepPeople, sourceLine, type PrepResult } from "../../src/MeetingPrep.tsx";
import { loadSmart } from "../../src/smart.ts";
import { setPref } from "../../src/prefs.ts";
import type { CalEvent } from "../../src/calendarDates.ts";
import { absent, mockApi, settle, show, type Routes } from "./helpers.tsx";

const READY = { enabled: true, model: "qwen2.5-1.5b", models: [{ id: "qwen2.5-1.5b", name: "Qwen", downloaded: true }], file: null, download: null, folder: "", freeBytes: null, loaded: false };
const EVENT = {
  id: "e1", calendarId: "c1", title: "Q1 planning review", start: "2099-01-07T13:00:00Z", end: "2099-01-07T14:00:00Z", allDay: false,
  status: "CONFIRMED", myStatus: "ACCEPTED", organizer: "Sara@x.test", attendees: [{ email: "erik@x.test", name: "Erik Holm", status: "ACCEPTED" }, { email: "sara@x.test", name: "Sara", status: "ACCEPTED" }],
  location: "Saturnus", description: "", readOnly: false, recurring: false, reminder: null,
} as unknown as CalEvent;
const BRIEF: PrepResult = {
  lines: ["Sara wants to go through the Q1 plan; Erik brings the heating numbers.", "The heat pump quote expires 15 Jan."],
  sources: [
    { id: "41", from: "Sara Nilsson <sara@x.test>", subject: "Planning review next week?", date: "2098-12-21 09:12" },
    { id: "42", from: "erik@x.test", subject: "Quote: heat pump", date: "2098-12-17 15:00" },
  ],
  language: "en", cut: false, seconds: 6.1,
};
const job = (result: PrepResult) => ({ job: { id: "j1", kind: "prep", status: "done", tokens: 0, maxTokens: 260, maxSeconds: 90, result } });

function routes(cached: PrepResult | null, made: PrepResult = BRIEF, more: Routes = {}): Routes {
  return {
    "GET /smart": READY,
    "POST /smart/jobs": (c: { body: any }) => (c.body.cachedOnly ? (cached ? job(cached) : { job: null }) : job(made)),
    ...more,
  };
}

test("the people asked about: the organizer and those invited, once each", () => {
  assert.deepEqual(prepPeople(EVENT), ["sara@x.test", "erik@x.test"]);
});

test("offered for a meeting to come, not a cancelled one or one that is over", () => {
  const now = new Date("2099-01-07T12:00:00Z");
  assert.equal(prepFits(EVENT, now), true);
  assert.equal(prepFits({ ...EVENT, status: "CANCELLED" }, now), false);
  assert.equal(prepFits(EVENT, new Date("2099-01-07T15:00:00Z")), false);
  assert.equal(prepFits({ ...EVENT, title: " " }, now), false);
});

test("a source: who sent it and the day, without the address", () => {
  assert.match(sourceLine(BRIEF.sources[0]!), /^Sara Nilsson · .*21/);
  assert.match(sourceLine(BRIEF.sources[1]!), /^erik@x\.test · /);
});

test("Prepare asks for the meeting's brief; its lines and sources show, and a source opens its message", async () => {
  const calls = mockApi(routes(null));
  await loadSmart();
  const opened: string[] = [];
  show(<MeetingPrep event={EVENT} onOpenMessage={(id) => opened.push(id)} />);
  const sec = await screen.findByRole("region", { name: "Before this meeting" });
  await settle();
  // asked whether a brief was made before, and none was
  assert.deepEqual(calls.find((c) => c.path === "/smart/jobs")?.body, { kind: "prep", title: "Q1 planning review", people: ["sara@x.test", "erik@x.test"], cachedOnly: true });
  fireEvent.click(screen.getByRole("button", { name: "Prepare" }));
  await waitFor(() => assert.match(sec.textContent ?? "", /heat pump quote expires 15 Jan/));
  const asked = calls.filter((c) => c.path === "/smart/jobs").at(-1)!.body;
  assert.deepEqual(asked, { kind: "prep", title: "Q1 planning review", people: ["sara@x.test", "erik@x.test"], refresh: false });
  assert.match(sec.textContent ?? "", /From 2 messages, read on this computer/);
  fireEvent.click(screen.getByRole("button", { name: /Quote: heat pump/ }));
  assert.deepEqual(opened, ["42"]);
});

test("a brief made before shows at once; no mail about it says so", async () => {
  mockApi(routes(BRIEF));
  await loadSmart();
  const { unmount } = show(<MeetingPrep event={EVENT} />);
  const sec = await screen.findByRole("region", { name: "Before this meeting" });
  await waitFor(() => assert.match(sec.textContent ?? "", /Erik brings the heating numbers/));
  absent(screen.queryByRole("button", { name: "Prepare" }));
  unmount();

  mockApi(routes(null, { ...BRIEF, lines: [], sources: [] }));
  show(<MeetingPrep event={EVENT} />);
  fireEvent.click(await screen.findByRole("button", { name: "Prepare" }));
  await screen.findByText("No recent mail about this meeting.");
});

test("nothing when the feature is off", async () => {
  setPref("smartMeetingPrep", false);
  const calls = mockApi(routes(BRIEF));
  await loadSmart();
  show(<MeetingPrep event={EVENT} />);
  await settle();
  absent(screen.queryByRole("region", { name: "Before this meeting" }));
  assert.ok(!calls.some((c) => c.path === "/smart/jobs"), "the mail isn't read");
  setPref("smartMeetingPrep", true);
});

test("files in Nextcloud named like the meeting are listed with the brief, as links (web addresses only)", async () => {
  const calls = mockApi(routes(BRIEF, BRIEF, {
    "GET /nextcloud/meeting-files": { connected: true, files: [
      { name: "Q1 planning.xlsx", path: "/Documents/Q1 planning.xlsx", url: "https://nc.example.test/f/1", where: "in Documents" },
      { name: "bad.pdf", path: "/bad.pdf", url: "javascript:alert(1)", where: "" },
    ] },
  }));
  await loadSmart();
  show(<MeetingPrep event={EVENT} />);
  const files = await screen.findByRole("group", { name: "Files in Nextcloud" });
  const links = files.querySelectorAll("a");
  assert.equal(links.length, 1);
  assert.equal(links[0]!.getAttribute("href"), "https://nc.example.test/f/1");
  assert.match(links[0]!.textContent ?? "", /Q1 planning\.xlsx\s*· in Documents/);
  assert.equal(calls.find((c) => c.path.startsWith("/nextcloud/meeting-files"))?.path, "/nextcloud/meeting-files?title=Q1%20planning%20review");
});

test("no files are looked for before there is a brief", async () => {
  const calls = mockApi(routes(null, BRIEF, { "GET /nextcloud/meeting-files": { connected: true, files: [] } }));
  await loadSmart();
  show(<MeetingPrep event={EVENT} />);
  await screen.findByRole("button", { name: "Prepare" });
  await settle();
  assert.ok(!calls.some((c) => c.path.startsWith("/nextcloud/meeting-files")));
});
