// The calendar's date maths and words (ui/src/calendarDates.ts): days in local time, the clock in another time zone,
// each view's range and heading, an event's time, reminder and repeat in words, and where timed events sit in a day.
import { test, mock } from "node:test";
import assert from "node:assert/strict";

const store = new Map<string, string>([["ncmail.pref.dateStyle", "24h"]]);
(globalThis as any).localStorage = { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => { store.set(k, v); }, removeItem: (k: string) => { store.delete(k); } };

const c = await import("../src/calendarDates.ts");
type CalEvent = Parameters<typeof c.startOf>[0];

const ev = (start: string, end: string, more: Partial<CalEvent> = {}): CalEvent => ({
  id: start + end, calendarId: "c", color: "", readOnly: false, uid: "u", recurrenceId: "", title: "", start, end, allDay: false,
  location: "", description: "", status: "", recurring: false, repeat: "", organizer: "", attendees: [], timeZone: "", reminder: null, myStatus: null, ...more,
});
const local = (y: number, m: number, d: number, h = 0, mi = 0) => new Date(y, m - 1, d, h, mi);
const iso = (y: number, m: number, d: number, h = 0, mi = 0) => local(y, m, d, h, mi).toISOString();
/** Thin and no-break spaces as spaces. */
const sp = (s: string) => s.replace(/[\u2009\u202f\u00a0]/g, " ");

test("days: the start of a day, of a Monday-first week, days later, and as YYYY-MM-DD", () => {
  const wed = local(2026, 12, 9, 15, 7);
  assert.deepEqual(c.sod(wed), local(2026, 12, 9));
  assert.deepEqual(c.sow(wed), local(2026, 12, 7));
  assert.deepEqual(c.sow(local(2026, 12, 13, 23)), local(2026, 12, 7)); // Sunday ends the week
  assert.deepEqual(c.sow(local(2026, 12, 7)), local(2026, 12, 7));
  assert.deepEqual(c.addDays(wed, 25), local(2027, 1, 3));
  assert.deepEqual(c.addDays(wed, -9), local(2026, 11, 30));
  assert.equal(c.ymd(local(2026, 3, 5)), "2026-03-05");
  assert.equal(c.hm(local(2026, 3, 5, 7, 4)), "07:04");
  assert.equal(c.pad(3), "03");
  assert.deepEqual(c.parseDay("2026-03-05"), local(2026, 3, 5));
  assert.deepEqual(c.parseDay("2026-03-05T10:00:00Z"), local(2026, 3, 5)); // only the date counts
  assert.ok(c.sameDay(local(2026, 3, 5, 0), local(2026, 3, 5, 23, 59)));
  assert.ok(!c.sameDay(local(2026, 3, 5), local(2026, 4, 5)));
});

test("an all-day event's dates are plain dates; a timed event's are moments", () => {
  const allDay = ev("2026-12-07", "2026-12-09", { allDay: true });
  assert.deepEqual([c.startOf(allDay), c.endOf(allDay)], [local(2026, 12, 7), local(2026, 12, 9)]);
  const timed = ev("2026-12-07T13:00:00Z", "2026-12-07T14:00:00Z");
  assert.equal(c.startOf(timed).toISOString(), "2026-12-07T13:00:00.000Z");
  assert.equal(c.endOf(timed).toISOString(), "2026-12-07T14:00:00.000Z");
});

test("the clock in another time zone, and the moment a clock time there stands for", () => {
  const at = new Date("2026-12-07T13:00:00Z");
  assert.deepEqual(c.wallIn(at, "Asia/Tokyo"), { date: "2026-12-07", time: "22:00" });
  assert.deepEqual(c.wallIn(at, "America/New_York"), { date: "2026-12-07", time: "08:00" });
  assert.deepEqual(c.wallIn(new Date("2026-12-07T20:00:00Z"), "Asia/Tokyo"), { date: "2026-12-08", time: "05:00" });
  assert.equal(c.atWall("2026-07-01", "09:00", "America/New_York").toISOString(), "2026-07-01T13:00:00.000Z"); // summer time
  assert.equal(c.atWall("2026-12-01", "09:00", "America/New_York").toISOString(), "2026-12-01T14:00:00.000Z");
  assert.equal(c.atWall("2026-12-08", "05:00", "Asia/Tokyo").toISOString(), "2026-12-07T20:00:00.000Z");
  // the day the clocks go forward in Stockholm: 09:00 is already summer time
  assert.equal(c.atWall("2026-03-29", "09:00", "Europe/Stockholm").toISOString(), "2026-03-29T07:00:00.000Z");
  // a zone that isn't one, and your own: as this computer's clock shows it
  assert.deepEqual(c.wallIn(local(2026, 12, 7, 9, 30), "Not/AZone"), { date: "2026-12-07", time: "09:30" });
  assert.deepEqual(c.atWall("2026-12-07", "09:30", "Not/AZone"), local(2026, 12, 7, 9, 30));
  assert.deepEqual(c.atWall("2026-12-07", "09:30", c.myZone()), local(2026, 12, 7, 9, 30));
  assert.ok(c.isZone("Europe/Stockholm") && c.isZone("UTC") && !c.isZone("Mars/Olympus"));
  assert.ok(c.zoneList().includes("Europe/Stockholm"));
  assert.ok(c.myZone().length > 0);
});

test("each view shows its days, and is headed by them", () => {
  const wed = local(2026, 12, 9, 15);
  assert.deepEqual(c.rangeOf("day", wed), [local(2026, 12, 9), local(2026, 12, 10)]);
  assert.deepEqual(c.rangeOf("week", wed), [local(2026, 12, 7), local(2026, 12, 14)]);
  // six whole weeks from the Monday on or before the 1st
  assert.deepEqual(c.rangeOf("month", wed), [local(2026, 11, 30), local(2027, 1, 11)]);
  assert.deepEqual(c.rangeOf("year", wed), [local(2026, 1, 1), local(2027, 1, 1)]);
  assert.deepEqual(c.rangeOf("agenda", wed), [local(2026, 12, 9), local(2027, 1, 8)]);
  assert.equal(c.titleOf("day", wed), "Wednesday, 9 December 2026");
  assert.equal(c.titleOf("month", wed), "December 2026");
  assert.equal(c.titleOf("year", wed), "2026");
  assert.equal(sp(c.titleOf("week", wed)), "7 – 13 December 2026");
  assert.equal(sp(c.titleOf("week", local(2026, 12, 2))), "30 November – 6 December 2026");
});

test("when an event is, in words", () => {
  assert.equal(c.whenText(ev("2026-12-07", "2026-12-08", { allDay: true })), "Monday, 7 December 2026 · all day");
  assert.equal(c.whenText(ev("2026-12-07", "2026-12-10", { allDay: true })), "Monday, 7 December 2026 – Wednesday, 9 December 2026");
  assert.equal(c.whenText(ev(iso(2026, 12, 7, 14), iso(2026, 12, 7, 15, 30))), "Monday, 7 December 2026, 14:00–15:30");
  assert.equal(c.whenText(ev(iso(2026, 12, 7, 22), iso(2026, 12, 8, 11))), "Monday, 7 December 2026 22:00 – Tuesday, 8 December 2026 11:00");
});

test("when a copy was made, as people say it", () => {
  mock.timers.enable({ apis: ["Date"], now: local(2026, 12, 9, 12) });
  try {
    assert.equal(c.fmtSince(iso(2026, 12, 9, 10, 42)), "10:42");
    assert.equal(c.fmtSince(iso(2026, 12, 8, 18, 5)), "yesterday 18:05");
    assert.equal(c.fmtSince(iso(2026, 12, 3, 19, 12)), "3 Dec 19:12");
  } finally {
    mock.timers.reset();
  }
});

test("reminders in words: the offered ones by name, others counted in days, hours or minutes", () => {
  assert.equal(c.reminderText(15), "15 minutes before");
  assert.equal(c.reminderText(0), "At the start");
  assert.equal(c.reminderText(2880), "2 days before");
  assert.equal(c.reminderText(4320), "3 days before");
  assert.equal(c.reminderText(180), "3 hours before");
  assert.equal(c.reminderText(45), "45 minutes before");
  assert.equal(c.reminderText(-1440), "1 day after the start");
  assert.equal(c.reminderText(-120), "2 hours after the start");
  assert.equal(c.reminderText(-1), "1 minute after the start");
  assert.deepEqual(c.REMINDERS.map((r) => r.value), [null, 0, 5, 10, 15, 30, 60, 120, 1440, 2880]);
});

test("how an event repeats, in words", () => {
  const on = (repeat: string, rrule?: string) => c.repeatText(ev(iso(2026, 1, 13, 9), iso(2026, 1, 13, 10), { repeat, rrule }));
  assert.equal(on("weekly"), "Every week");
  assert.equal(on("yearly"), "Every year");
  assert.equal(on("custom", "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE"), "Every 2 weeks on Monday and Wednesday");
  assert.equal(on("custom", "FREQ=HOURLY"), "Custom repeat");
  assert.equal(on("custom"), "Custom repeat");
  assert.equal(on("fortnightly"), "Repeats");
});

test("a day's timed events: overlapping ones side by side, the rest full width", () => {
  const day = local(2026, 12, 7);
  const a = ev(iso(2026, 12, 7, 9), iso(2026, 12, 7, 10, 30), { id: "a" });
  const b = ev(iso(2026, 12, 7, 10), iso(2026, 12, 7, 11), { id: "b" });
  const cc = ev(iso(2026, 12, 7, 10, 45), iso(2026, 12, 7, 12), { id: "c" }); // fits under a, beside b
  const d = ev(iso(2026, 12, 7, 13), iso(2026, 12, 7, 14), { id: "d" });
  const allDay = ev("2026-12-07", "2026-12-08", { id: "all", allDay: true });
  const other = ev(iso(2026, 12, 8, 9), iso(2026, 12, 8, 10), { id: "other" });
  const segs = c.layoutDay(day, [d, cc, b, a, allDay, other]);
  assert.deepEqual(segs.map((s) => [s.e.id, s.col, s.cols, s.top, s.height]), [
    ["a", 0, 2, 9 * c.HOUR, 1.5 * c.HOUR],
    ["b", 1, 2, 10 * c.HOUR, c.HOUR],
    ["c", 0, 2, 10.75 * c.HOUR, 1.25 * c.HOUR],
    ["d", 0, 1, 13 * c.HOUR, c.HOUR],
  ]);
});

test("events crossing midnight are cut to the day; very short ones still get a line", () => {
  const day = local(2026, 12, 7);
  const night = ev(iso(2026, 12, 6, 22), iso(2026, 12, 7, 2), { id: "night" });
  const late = ev(iso(2026, 12, 7, 23), iso(2026, 12, 8, 1), { id: "late" });
  const blip = ev(iso(2026, 12, 7, 8), iso(2026, 12, 7, 8, 5), { id: "blip" });
  const blip2 = ev(iso(2026, 12, 7, 8, 10), iso(2026, 12, 7, 8, 15), { id: "blip2" }); // starts before the first one's line ends
  const none = ev(iso(2026, 12, 7, 12), iso(2026, 12, 7, 12), { id: "none" }); // no length, but in the day
  const atEnd = ev(iso(2026, 12, 8), iso(2026, 12, 8), { id: "atEnd" }); // the next day's
  const segs = c.layoutDay(day, [late, night, blip, blip2, none, atEnd]);
  assert.deepEqual(segs.map((s) => [s.e.id, s.top, s.height, s.col, s.cols]), [
    ["night", 0, 2 * c.HOUR, 0, 1],
    ["blip", 8 * c.HOUR, 20, 0, 2],
    ["blip2", (8 + 10 / 60) * c.HOUR, 20, 1, 2],
    ["none", 12 * c.HOUR, 20, 0, 1],
    ["late", 23 * c.HOUR, c.HOUR, 0, 1],
  ]);
});

test("an event over several days is one bar where the days beside it show it at the same height", () => {
  const day = (id: string, from: string, to: string) => ev(from, to, { id, allDay: true });
  const fair = day("fair", "2027-01-04", "2027-01-07"), off = day("off", "2027-01-05", "2027-01-06"), call = ev(iso(2027, 1, 4, 9), iso(2027, 1, 4, 10), { id: "call" });
  // what began first stays on top, then the longest; those with a time come after
  assert.deepEqual([call, off, fair].sort(c.inDayOrder).map((e) => e.id), ["fair", "off", "call"]);
  const days = [[fair, call], [fair, off], [fair]];
  assert.deepEqual([0, 1, 2].map((d) => c.joins(days, d, 0)), [{ before: false, after: true }, { before: true, after: true }, { before: true, after: false }]);
  assert.deepEqual(c.joins(days, 1, 1), { before: false, after: false });
  // at another height the day after: each its own
  assert.deepEqual(c.joins([[fair], [off, fair]], 0, 0), { before: false, after: false });
  assert.deepEqual(c.joins([[call], [call]], 0, 0), { before: false, after: false });
});

test("a place that is only a link is shown short; other places stay as they are", () => {
  assert.deepEqual(c.linkPlace(" https://www.meet.example/office/ "), { url: "https://www.meet.example/office/", shown: "meet.example/office" });
  for (const p of ["", "Room 4", "Room 4, https://meet.example/x", "javascript:alert(1)", "https://"]) assert.equal(c.linkPlace(p), null, p);
});
