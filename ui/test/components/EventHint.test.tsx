// "Add this to your calendar?" (ui/src/EventHint.tsx): the line under the sender when a message proposes a meeting,
// what it asks of the service, and what Add, × and the setting do.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { EventHint, clashes, eventTimes, hiddenHints, hideHint, whenLine, type ProposedEvent } from "../../src/EventHint.tsx";
import { loadSmart } from "../../src/smart.ts";
import { setPref } from "../../src/prefs.ts";
import type { CalEvent } from "../../src/Calendar.tsx";
import { absent, mockApi, settle, show, writes, type Routes } from "./helpers.tsx";

const PROPOSED: ProposedEvent = { title: "Q1 planning review", date: "2099-01-07", start: "14:00", end: "15:00", endGuessed: true, place: "Saturnus", whenWords: "Thursday next week at 2" };
const READY = { enabled: true, model: "qwen2.5-1.5b", models: [{ id: "qwen2.5-1.5b", name: "Qwen", downloaded: true }], file: null, download: null, folder: "", freeBytes: null, loaded: false };
const CAL = { id: "c1", name: "Work", color: "#36c", enabled: true, readOnly: false, account: "nc" };

function routes(event: ProposedEvent | null, more: Routes = {}): Routes {
  return {
    "GET /smart": READY,
    "POST /smart/jobs": { job: { id: "j1", kind: "event", status: "done", tokens: 0, maxTokens: 160, maxSeconds: 60, result: { event } } },
    "GET /calendar/calendars": [{ ...CAL, id: "ro", name: "Holidays", readOnly: true }, CAL],
    "GET /calendar/events": { events: [], errors: [] },
    "POST /calendar/events": { id: "e1", queued: false },
    ...more,
  };
}
const at = (start: string, end: string, more: Partial<CalEvent> = {}) => ({ id: "x", title: "Dentist", start, end, allDay: false, status: "CONFIRMED", myStatus: null, ...more }) as CalEvent;

test("a proposed time, as the calendar takes it; a whole day as that day and the next", () => {
  const w = eventTimes(PROPOSED);
  assert.equal(w.allDay, false);
  assert.equal(new Date(w.start).getTime(), new Date(2099, 0, 7, 14, 0).getTime());
  assert.equal(new Date(w.end).getTime(), new Date(2099, 0, 7, 15, 0).getTime());
  assert.deepEqual(eventTimes({ ...PROPOSED, start: null, end: null }), { allDay: true, start: "2099-01-07", end: "2099-01-08" });
  assert.match(whenLine(PROPOSED), /7/);
  assert.match(whenLine(PROPOSED), /14:00|2:00/);
});

test("what clashes: timed events that overlap, not all-day ones, declined or cancelled ones", () => {
  const s = (h: number, m = 0) => new Date(2099, 0, 7, h, m).toISOString();
  assert.equal(clashes(PROPOSED, [at(s(13), s(14))]).length, 0, "ends as it starts");
  assert.equal(clashes(PROPOSED, [at(s(14, 30), s(16))]).length, 1);
  assert.equal(clashes(PROPOSED, [at(s(14, 30), s(16), { allDay: true })]).length, 0);
  assert.equal(clashes(PROPOSED, [at(s(14, 30), s(16), { myStatus: "DECLINED" })]).length, 0);
  assert.equal(clashes(PROPOSED, [at(s(14, 30), s(16), { status: "CANCELLED" })]).length, 0);
  assert.equal(clashes({ ...PROPOSED, start: null, end: null }, [at(s(14, 30), s(16))]).length, 0);
});

test("hidden hints are remembered, the newest few hundred", () => {
  for (let i = 0; i < 305; i++) hideHint(`m${i}`);
  const l = hiddenHints();
  assert.equal(l.length, 300);
  assert.ok(l.includes("m304") && !l.includes("m0"));
});

test("a proposed meeting shows one line; Add puts it in the first calendar you can write to", async () => {
  const calls = mockApi(routes(PROPOSED));
  await loadSmart();
  show(<EventHint messageId="m1" />);
  const line = await screen.findByRole("group", { name: "Add this to your calendar?" });
  assert.match(line.textContent ?? "", /Q1 planning review/);
  assert.match(line.textContent ?? "", /Saturnus/);
  assert.match(line.textContent ?? "", /\(end guessed\)/);
  await waitFor(() => assert.match(line.textContent ?? "", /you're free/));
  assert.deepEqual(calls.find((c) => c.method === "POST" && c.path === "/smart/jobs")?.body, { kind: "event", messageIds: ["m1"] });

  fireEvent.click(screen.getByRole("button", { name: "Add to calendar" }));
  await waitFor(() => assert.ok(writes(calls).some((c) => c.path === "/calendar/events")));
  const added = writes(calls).find((c) => c.path === "/calendar/events")!.body;
  assert.equal(added.calendarId, "c1", "not the read-only one");
  assert.equal(added.title, "Q1 planning review");
  assert.equal(added.location, "Saturnus");
  assert.equal(added.allDay, false);
  assert.equal(new Date(added.start).getTime(), new Date(2099, 0, 7, 14).getTime());
  await screen.findByText("Added to Work");
  absent(screen.queryByRole("group", { name: "Add this to your calendar?" }), "gone once added");
  assert.ok(hiddenHints().includes("m1"));
});

test("a clash is named; × hides the line for this message", async () => {
  mockApi(routes(PROPOSED, { "GET /calendar/events": { events: [at(new Date(2099, 0, 7, 14, 30).toISOString(), new Date(2099, 0, 7, 16).toISOString())], errors: [] } }));
  await loadSmart();
  const { unmount } = show(<EventHint messageId="m2" />);
  const line = await screen.findByRole("group", { name: "Add this to your calendar?" });
  await waitFor(() => assert.match(line.textContent ?? "", /clashes with Dentist/));
  fireEvent.click(screen.getByRole("button", { name: "Not now" }));
  absent(screen.queryByRole("group", { name: "Add this to your calendar?" }));
  unmount();
  // opened again: not asked again
  const calls = mockApi(routes(PROPOSED));
  show(<EventHint messageId="m2" />);
  await settle();
  absent(screen.queryByRole("group", { name: "Add this to your calendar?" }));
  assert.ok(!calls.some((c) => c.path === "/smart/jobs"));
});

test("nothing when there is no meeting, no calendar to write to, or the setting is off", async () => {
  mockApi(routes(null));
  await loadSmart();
  show(<EventHint messageId="m3" />);
  await settle(); await settle();
  absent(screen.queryByRole("group", { name: "Add this to your calendar?" }));

  mockApi(routes(PROPOSED, { "GET /calendar/calendars": [{ ...CAL, readOnly: true }] }));
  show(<EventHint messageId="m4" />);
  await settle(); await settle();
  absent(screen.queryByRole("group", { name: "Add this to your calendar?" }));

  setPref("smartEventHints", false);
  const calls = mockApi(routes(PROPOSED));
  show(<EventHint messageId="m5" />);
  await settle();
  absent(screen.queryByRole("group", { name: "Add this to your calendar?" }));
  assert.ok(!calls.some((c) => c.path === "/smart/jobs"), "the model isn't asked");
});
