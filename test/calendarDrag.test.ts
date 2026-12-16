// the clock changes in Stockholm on 29 March 2026 (02:00 becomes 03:00) and 25 October 2026 (03:00 becomes 02:00)
process.env.TZ = "Europe/Stockholm";
import { test } from "node:test";
import assert from "node:assert/strict";
import { daysBetween, mayDrag, moveBody, moveByDays, moveDates, moveTimed, othersOf, snap, wallAdd } from "../ui/src/calendarDrag.ts";

/** Moving an event by dragging it in the calendar (ui/src/calendarDrag.ts). */

const at = (y: number, mo: number, d: number, h = 0, mi = 0) => new Date(y, mo - 1, d, h, mi);
const hours = (a: Date, b: Date) => (b.getTime() - a.getTime()) / 3_600_000;

test("the start lands on the grid's 15-minute steps, on the day", () => {
  assert.equal(snap(9 * 60 + 7), 9 * 60);
  assert.equal(snap(9 * 60 + 8), 9 * 60 + 15);
  assert.equal(snap(14 * 60 + 52), 14 * 60 + 45);
  assert.equal(snap(14 * 60 + 53), 15 * 60);
  assert.equal(snap(-20), 0, "not before the day starts");
  assert.equal(snap(24 * 60 + 30), 23 * 60 + 45, "not after its last step");
  assert.equal(snap(10 * 60 + 20, 30), 10 * 60 + 30, "another step size");
});

test("in the week view it moves to the day and time it is dropped at, as long as it was", () => {
  const ev = { start: at(2026, 12, 14, 9, 0), end: at(2026, 12, 14, 10, 30) }; // Monday 9:00–10:30
  const r = moveTimed(ev, { day: at(2026, 12, 14), minutes: 9 * 60 }, { day: at(2026, 12, 17), minutes: snap(14 * 60 + 4) });
  assert.deepEqual([r.start, r.end], [at(2026, 12, 17, 14, 0), at(2026, 12, 17, 15, 30)]);
  // earlier the same day
  const s = moveTimed(ev, { day: at(2026, 12, 14), minutes: 9 * 60 }, { day: at(2026, 12, 14), minutes: 7 * 60 + 45 });
  assert.deepEqual([s.start, s.end], [at(2026, 12, 14, 7, 45), at(2026, 12, 14, 9, 15)]);
  // dropped where it was: the same times
  const same = moveTimed(ev, { day: at(2026, 12, 14), minutes: 9 * 60 }, { day: at(2026, 12, 14), minutes: 9 * 60 });
  assert.deepEqual([same.start, same.end], [ev.start, ev.end]);
  // to the previous week (a day before the week shown starts is still a day)
  const back = moveTimed(ev, { day: at(2026, 12, 14), minutes: 9 * 60 }, { day: at(2026, 12, 13), minutes: 9 * 60 });
  assert.deepEqual(back.start, at(2026, 12, 13, 9, 0));
});

test("an event that started the day before moves by as much as the part dragged", () => {
  // 22:00 Monday to 01:00 Tuesday, taken by its part on Tuesday (shown from 00:00) and dropped on Wednesday at 02:00
  const ev = { start: at(2026, 12, 14, 22), end: at(2026, 12, 15, 1) };
  const r = moveTimed(ev, { day: at(2026, 12, 15), minutes: 0 }, { day: at(2026, 12, 16), minutes: 2 * 60 });
  assert.deepEqual([r.start, r.end], [at(2026, 12, 16, 0), at(2026, 12, 16, 3)]);
});

test("across a clock change it keeps its time on the clock and its length", () => {
  // Friday 27 March 9:00–10:00 (UTC+1) to Monday 30 March (UTC+2): still 9:00 there, an hour long
  const ev = { start: at(2026, 3, 27, 9), end: at(2026, 3, 27, 10) };
  const r = moveTimed(ev, { day: at(2026, 3, 27), minutes: 9 * 60 }, { day: at(2026, 3, 30), minutes: 9 * 60 });
  assert.deepEqual([r.start.getHours(), r.start.getMinutes(), r.start.getDate()], [9, 0, 30]);
  assert.equal(hours(r.start, r.end), 1);
  assert.equal(r.start.toISOString(), "2026-03-30T07:00:00.000Z");
  assert.equal(daysBetween(at(2026, 3, 27), at(2026, 3, 30)), 3);
  // on the day the clock goes back (25 October has 25 hours): a day is still a day
  assert.equal(daysBetween(at(2026, 10, 24), at(2026, 10, 26)), 2);
  const o = moveByDays({ start: at(2026, 10, 24, 18), end: at(2026, 10, 24, 20) }, 2);
  assert.deepEqual([o.start, hours(o.start, o.end)], [at(2026, 10, 26, 18), 2]);
  assert.deepEqual(wallAdd(at(2026, 3, 28, 12), 1), at(2026, 3, 29, 12));
});

test("in the month view it moves by days and keeps its time", () => {
  const ev = { start: at(2026, 12, 3, 14, 20), end: at(2026, 12, 3, 15, 5) };
  const r = moveByDays(ev, daysBetween(at(2026, 12, 3), at(2026, 12, 22)));
  assert.deepEqual([r.start, r.end], [at(2026, 12, 22, 14, 20), at(2026, 12, 22, 15, 5)]);
  // into the next month and year
  const n = moveByDays(ev, daysBetween(at(2026, 12, 3), at(2027, 1, 2)));
  assert.deepEqual(n.start, at(2027, 1, 2, 14, 20));
});

test("an all-day event moves by days, the days it lasts kept", () => {
  assert.deepEqual(moveDates("2026-12-14", "2026-12-15", 3), { start: "2026-12-17", end: "2026-12-18" });
  assert.deepEqual(moveDates("2026-12-30", "2027-01-02", 2), { start: "2027-01-01", end: "2027-01-04" });
  assert.deepEqual(moveDates("2026-03-28", "2026-03-30", 1), { start: "2026-03-29", end: "2026-03-31" }, "across the clock change");
  assert.deepEqual(moveDates("2026-03-02", "2026-03-03", -2), { start: "2026-02-28", end: "2026-03-01" });
});

test("who may drag an event", () => {
  const base = { readOnly: false, organizer: "", attendees: [], myStatus: null };
  // your own, nobody invited (with or without an organizer written on it)
  assert.ok(mayDrag(base));
  assert.ok(mayDrag({ ...base, organizer: "me@x.org", attendees: [{ email: "ME@x.org" }] }), "only the organizer's own line");
  // a meeting you organize
  assert.ok(mayDrag({ ...base, organizer: "me@x.org", attendees: [{ email: "bo@x.org" }], isOrganizer: true }));
  // an invitation from someone else
  assert.ok(!mayDrag({ ...base, organizer: "boss@x.org", attendees: [{ email: "me@x.org" }], myStatus: "ACCEPTED" }));
  assert.ok(!mayDrag({ ...base, organizer: "boss@x.org", attendees: [{ email: "me@x.org" }], myStatus: "NEEDS-ACTION", isOrganizer: false }));
  // someone else's meeting in a calendar shared with you (you aren't invited)
  assert.ok(!mayDrag({ ...base, organizer: "ann@x.org", attendees: [{ email: "bo@x.org" }] }));
  // a read-only calendar: not even your own
  assert.ok(!mayDrag({ ...base, readOnly: true }));
  assert.ok(!mayDrag({ ...base, readOnly: true, organizer: "me@x.org", attendees: [{ email: "bo@x.org" }], isOrganizer: true }));
  assert.equal(othersOf({ organizer: "me@x.org", attendees: [{ email: "me@x.org" }, { email: "a@x.org" }, { email: "b@x.org" }] }), 2);
});

test("the change sent: only this one, or the whole series, keeping the event's time zone", () => {
  const occ = { start: "2026-12-16T08:00:00.000Z", allDay: false, recurring: true };
  const to = { start: "2026-12-17T13:00:00.000Z", end: "2026-12-17T14:00:00.000Z" };
  assert.deepEqual(moveBody(occ, to, "occurrence", true), { ...to, allDay: false, scope: "occurrence", occurrenceStart: occ.start });
  // all of them: moved by as much as this one was (the server works it out from where this one was)
  assert.deepEqual(moveBody(occ, to, "series", true), { ...to, allDay: false, scope: "series", occurrenceStart: occ.start });
  // not repeating: the event itself, whatever was asked
  assert.equal(moveBody({ ...occ, recurring: false }, to, "occurrence", true).scope, "series");
  // the people invited not told
  assert.equal(moveBody(occ, to, "series", false).notify, false);
  assert.ok(!("timeZone" in moveBody(occ, to, "series", true)), "the event keeps its own time zone");
  assert.deepEqual(moveBody({ start: "2026-12-14", allDay: true, recurring: false }, { start: "2026-12-17", end: "2026-12-18" }, "series", true).allDay, true);
});
