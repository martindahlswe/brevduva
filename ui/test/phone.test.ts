// The phone layout's words and days (ui/src/calendarDates.ts): three days stand in for a week, in titles short enough for
// a phone's title bar. Its looks are in phone.css, which must not reach a wider window.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const store = new Map<string, string>([["ncmail.pref.dateStyle", "24h"], ["ncmail.pref.lang", "en"]]);
(globalThis as any).localStorage = { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => { store.set(k, v); }, removeItem: (k: string) => { store.delete(k); } };
const c = await import("../src/calendarDates.ts");
/** Thin and no-break spaces as spaces, and no spaces around a dash (they differ between versions of the language data). */
const sp = (s: string) => s.replace(/[\u2009\u202f\u00a0]/g, " ").replace(/ ?– ?/g, "–");
const day = (y: number, m: number, d: number) => new Date(y, m - 1, d);

test("a phone shows three days for a week and a month for a year, and the other views as they are", () => {
  assert.deepEqual((["day", "three", "week", "month", "year", "agenda"] as const).map(c.phoneView), ["day", "three", "three", "month", "month", "agenda"]);
});

test("three days start on the chosen day, not on a Monday", () => {
  const wed = new Date(2026, 11, 30, 15, 7);
  assert.deepEqual(c.rangeOf("three", wed), [day(2026, 12, 30), day(2027, 1, 2)]);
});

test("the arrows go as far as the view shows", () => {
  const d = day(2026, 12, 30);
  assert.deepEqual(c.stepFrom("day", d, 1), day(2026, 12, 31));
  assert.deepEqual(c.stepFrom("three", d, 1), day(2027, 1, 2));
  assert.deepEqual(c.stepFrom("three", d, -1), day(2026, 12, 27));
  assert.deepEqual(c.stepFrom("week", d, 1), day(2027, 1, 6));
  assert.deepEqual(c.stepFrom("agenda", d, -1), day(2026, 11, 30));
  // from the 31st, a month on is the next month, not the one after
  assert.deepEqual(c.stepFrom("month", day(2027, 1, 31), 1), day(2027, 2, 1));
  assert.deepEqual(c.stepFrom("year", d, 1), day(2027, 1, 1));
});

test("the title bar's words: short, with the month of what is shown", () => {
  const d = day(2026, 12, 29);
  assert.match(sp(c.shortTitleOf("three", d)), /^29–31 December$/);
  assert.match(sp(c.shortTitleOf("three", day(2026, 12, 30))), /^30 Dec–1 Jan$/);
  assert.match(sp(c.shortTitleOf("day", d)), /^Tue,? 29 December$/);
  assert.equal(sp(c.shortTitleOf("agenda", d)), "From 29 December");
  assert.equal(c.shortTitleOf("month", d), c.titleOf("month", d));
});

test("phone.css only changes a window as narrow as a phone", () => {
  const css = readFileSync(new URL("../src/phone.css", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const rules = css.slice(0, css.indexOf("@media")).trim().split("\n").map((l) => l.trim()).filter(Boolean);
  assert.deepEqual(rules, [".phone-bar { display: contents; }", ".phone-tabs, .phone-acts { display: none; }"]);
  // every top-level block after them is for that width
  let level = 0, head = "";
  for (let i = css.indexOf("@media"); i < css.length; i++) {
    if (css[i] === "{") { if (level++ === 0) { assert.match(head.trim(), /^@media .*\(max-width: 560px\)/); head = ""; } }
    else if (css[i] === "}") level--;
    else if (level === 0) head += css[i];
  }
  assert.equal(level, 0);
});
