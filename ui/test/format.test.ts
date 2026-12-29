// Dates and times (ui/src/format.ts): the "dateStyle" setting picks one convention for every screen (24-hour day-month,
// or 12-hour month-day), and in Swedish the words and the order are Swedish whatever the style.
import { test } from "node:test";
import assert from "node:assert/strict";

const store = new Map<string, string>();
(globalThis as any).localStorage = { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => { store.set(k, v); }, removeItem: (k: string) => { store.delete(k); } };

const { setPref } = await import("../src/prefs.ts");
const { setLangOverride } = await import("../src/i18n.ts");
const f = await import("../src/format.ts");

const mon = new Date(2026, 11, 7, 14, 5); // Monday 7 December 2026, 14:05
const later = new Date(2026, 11, 7, 15, 30);
const sun = new Date(2026, 11, 13);
const nov30 = new Date(2026, 10, 30);

/** Every shape, as the app shows it in this style and language (the thin and no-break spaces engines put in, as spaces). */
const spaced = (o: Record<string, unknown>) => Object.fromEntries(Object.entries(o).map(([k, v]) => [k, typeof v === "string" ? v.replace(/[\u2009\u202f\u00a0]/g, " ") : v]));
const shapes = () => spaced({
  time: f.fmtTime(mon), range: f.fmtTimeRange(mon, later), hour: f.fmtHour(14), twelve: f.uses12h(), periods: f.dayPeriods(),
  longDay: f.fmtLongDay(mon), month: f.fmtMonth(mon), short: f.fmtShortDate(mon), medium: f.fmtMediumDate(mon),
  long: f.fmtLongDate(mon), noYear: f.fmtLongDate(mon, false), weekday: f.fmtWeekday(mon), head: f.fmtDayShort(mon),
  full: f.fmtFullDate(mon), dateTime: f.fmtDateTime(mon), week: f.fmtDayRange(mon, sun), across: f.fmtDayRange(nov30, mon),
  other: f.fmtWith(mon, { day: "numeric", month: "short", hour: "numeric", minute: "2-digit" }),
});

test("24-hour style: day before month, a 24-hour clock", () => {
  setLangOverride("en");
  setPref("dateStyle", "24h");
  assert.equal(f.locale(), "en-GB");
  assert.deepEqual(shapes(), {
    time: "14:05", range: "14:05–15:30", hour: "14:00", twelve: false, periods: ["AM", "PM"],
    longDay: "Monday, 7 December 2026", month: "December 2026", short: "7 Dec", medium: "7 Dec 2026",
    long: "7 December 2026", noYear: "7 December", weekday: "Mon", head: "Mon 7",
    full: "Monday, 7 December 2026", dateTime: "7 Dec 2026, 14:05", week: "7 – 13 December 2026", across: "30 November – 7 December 2026",
    other: "7 Dec, 14:05",
  });
});

test("12-hour style: month before day, a 12-hour clock, the day first in column heads", () => {
  setLangOverride("en");
  setPref("dateStyle", "12h");
  assert.equal(f.locale(), "en-US");
  assert.deepEqual(shapes(), {
    time: "2:05 PM", range: "2:05 – 3:30 PM", hour: "2 PM", twelve: true, periods: ["AM", "PM"],
    longDay: "Monday, December 7, 2026", month: "December 2026", short: "Dec 7", medium: "Dec 7, 2026",
    long: "December 7, 2026", noYear: "December 7", weekday: "Mon", head: "7 Mon",
    full: "Monday, December 7, 2026", dateTime: "Dec 7, 2026, 2:05 PM", week: "December 7 – 13, 2026", across: "November 30 – December 7, 2026",
    other: "Dec 7, 2:05 PM",
  });
});

test("in Swedish the words are Swedish; the style still picks the clock", () => {
  setLangOverride("sv");
  setPref("dateStyle", "24h");
  assert.equal(f.locale(), "sv-SE");
  assert.deepEqual(shapes(), {
    time: "14:05", range: "14:05–15:30", hour: "14:00", twelve: false, periods: ["AM", "PM"],
    longDay: "måndag 7 december 2026", month: "december 2026", short: "7 dec.", medium: "7 dec. 2026",
    long: "7 december 2026", noYear: "7 december", weekday: "mån", head: "mån 7",
    full: "måndag 7 december 2026", dateTime: "7 dec. 2026 14:05", week: "7–13 december 2026", across: "30 november–7 december 2026",
    other: "7 dec. 14:05",
  });
  setPref("dateStyle", "12h");
  assert.equal(f.fmtTime(mon), "2:05 em");
  assert.deepEqual(f.dayPeriods(), ["fm", "em"]);
  assert.equal(f.uses12h(), true);
  setLangOverride(null);
});

test("Automatic follows this browser's own conventions", () => {
  setLangOverride("en");
  setPref("dateStyle", "auto");
  assert.equal(f.locale(), undefined);
  assert.equal(f.fmtTime(mon), new Intl.DateTimeFormat([], { hour: "numeric", minute: "2-digit" }).format(mon));
  setLangOverride(null);
});

test("a change of style is seen at once (nothing formatted earlier is kept)", () => {
  setLangOverride("en");
  setPref("dateStyle", "24h");
  assert.equal(f.fmtTime(mon), "14:05");
  setPref("dateStyle", "12h");
  assert.equal(f.fmtTime(mon), "2:05 PM");
  setLangOverride(null);
});

test("a year is written only when it is another one than now", () => {
  setLangOverride("en");
  setPref("dateStyle", "24h");
  const plain = (s: string) => s.replace(/[\u2009\u202f\u00a0]/g, " ");
  const now = new Date(2026, 5, 1), next = new Date(2027, 0, 5);
  assert.equal(plain(f.fmtStamp(mon, now)), "7 Dec, 14:05");
  assert.equal(plain(f.fmtStamp(mon, next)), "7 Dec 2026, 14:05");
  assert.equal(plain(f.fmtDayTimes(mon, later, now)), "Monday 7 December, 14:05–15:30");
  assert.equal(plain(f.fmtDayTimes(mon, null, now)), "Monday 7 December, 14:05");
  assert.equal(plain(f.fmtDayTimes(mon, mon, next)), "Monday, 7 December 2026, 14:05");
  setLangOverride(null);
});

test("days in two different years are written short", () => {
  setLangOverride("en");
  setPref("dateStyle", "24h");
  assert.equal(f.fmtDayRange(new Date(2026, 11, 28), new Date(2027, 0, 3)).replace(/[\u2009\u202f\u00a0]/g, " "), "28 Dec 2026 – 3 Jan 2027");
  setLangOverride(null);
});
