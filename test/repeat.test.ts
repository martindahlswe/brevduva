import { test } from "node:test";
import assert from "node:assert/strict";
import { defaultForm, describe, describeRule, parseRule, simpleOf, toRule, type RepeatForm } from "../ui/src/repeat.ts";

/** The custom repeat dialog: RRULE to the form and back, and in words. */

const tue = new Date(2026, 0, 13, 9, 0); // Tuesday 13 January 2026, the 2nd Tuesday
const fri = new Date(2026, 0, 30, 9, 0); // Friday 30 January 2026, the last Friday (and weekday)
const sameParts = (a: string, b: string) => assert.deepEqual(a.split(";").sort(), b.split(";").sort(), `${a} vs ${b}`);

test("rules the form can show come back the same", () => {
  const rules: [string, Date, string][] = [
    ["FREQ=DAILY", tue, "Every day"],
    ["FREQ=DAILY;INTERVAL=3", tue, "Every 3 days"],
    ["FREQ=WEEKLY", tue, "Every week on Tuesday"],
    ["FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE", tue, "Every 2 weeks on Monday and Wednesday"],
    ["FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR", tue, "Every weekday"],
    ["FREQ=WEEKLY;BYDAY=MO,WE,FR;COUNT=10", tue, "Every week on Monday, Wednesday and Friday, 10 times"],
    ["FREQ=MONTHLY", tue, "Every month on day 13"],
    ["FREQ=MONTHLY;BYDAY=2TU", tue, "Every month on the 2nd Tuesday"],
    ["FREQ=MONTHLY;INTERVAL=3;BYDAY=-1FR;UNTIL=20261231", fri, "Every 3 months on the last Friday, until 31 December 2026"],
    ["FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1", fri, "Every month on the last weekday"],
    ["FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=1", fri, "Every month on the last day, once"],
    ["FREQ=YEARLY", tue, "Every year on 13 January"],
    ["FREQ=YEARLY;BYMONTH=1;BYDAY=2TU", tue, "Every year on the 2nd Tuesday of January"],
  ];
  for (const [rule, start, words] of rules) {
    const f = parseRule(rule, start);
    assert.ok(f, rule);
    sameParts(toRule(f, start), rule);
    assert.equal(describe(f, start), words);
    assert.equal(describeRule(rule, start), words);
  }
});

test("other ways of writing the same rule are read", () => {
  // as servers write them back, or other apps write them
  const read = (rule: string, start = tue) => parseRule(rule, start)!;
  assert.deepEqual(read("FREQ=MONTHLY;COUNT=3;BYDAY=2TU"), { ...defaultForm(tue, "MONTHLY"), on: "nth", nth: 2, nthDay: "TU", end: "count", count: 3 });
  assert.equal(toRule(read("FREQ=MONTHLY;BYDAY=TU;BYSETPOS=2"), tue), "FREQ=MONTHLY;BYDAY=2TU");
  assert.equal(toRule(read("FREQ=MONTHLY;BYMONTHDAY=13"), tue), "FREQ=MONTHLY");
  assert.equal(toRule(read("FREQ=YEARLY;BYMONTH=1;BYMONTHDAY=13"), tue), "FREQ=YEARLY");
  assert.equal(toRule(read("RRULE:freq=daily;byday=MO,TU,WE,TH,FR"), tue), "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR");
  assert.equal(toRule(read("FREQ=WEEKLY;BYDAY=TU;WKST=SU"), tue), "FREQ=WEEKLY");
  // an UNTIL with a time: the day it is then
  assert.equal(read("FREQ=DAILY;UNTIL=20260331T120000Z").until, "2026-03-31");
  assert.equal(read("FREQ=DAILY;UNTIL=20260331T235959").until, "2026-03-31");
});

test("rules the form can't show are left as they are", () => {
  for (const rule of ["FREQ=HOURLY", "FREQ=DAILY;BYHOUR=9,17", "FREQ=MONTHLY;BYMONTHDAY=1,15", "FREQ=MONTHLY;BYMONTHDAY=20", "FREQ=YEARLY;BYWEEKNO=20",
    "FREQ=YEARLY;BYMONTH=3", "FREQ=MONTHLY;BYDAY=MO,TU;BYSETPOS=1,2", "FREQ=WEEKLY;BYDAY=1MO", "FREQ=DAILY;COUNT=2;UNTIL=20260101", "FREQ=WEEKLY;INTERVAL=2;WKST=SU",
    "FREQ=DAILY;FREQ=WEEKLY", "nonsense", ""]) {
    assert.equal(parseRule(rule, tue), null, rule);
    assert.equal(describeRule(rule, tue), "Custom repeat", rule);
  }
});

test("forms to rules", () => {
  const f = (p: Partial<RepeatForm>, start = tue): string => toRule({ ...defaultForm(start), ...p }, start);
  assert.equal(f({ freq: "WEEKLY", days: ["WE", "MO"] }), "FREQ=WEEKLY;BYDAY=MO,WE");
  assert.equal(f({ freq: "WEEKLY", interval: 2, end: "until", until: "2026-06-30" }), "FREQ=WEEKLY;INTERVAL=2;UNTIL=20260630");
  assert.equal(f({ freq: "MONTHLY", on: "nth", nth: -1, nthDay: "FR", end: "count", count: 5 }, fri), "FREQ=MONTHLY;BYDAY=-1FR;COUNT=5");
  assert.equal(f({ freq: "YEARLY", on: "lastWeekday" }, fri), "FREQ=YEARLY;BYMONTH=1;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1");
  // the defaults follow the start: the 2nd Tuesday, the last Friday
  assert.deepEqual([defaultForm(tue).nth, defaultForm(tue).nthDay, defaultForm(fri).nth], [2, "TU", -1]);
  // a form that is one of the editor's simple choices is shown as that
  assert.equal(simpleOf(defaultForm(tue), tue), "weekly");
  assert.equal(simpleOf({ ...defaultForm(tue), freq: "MONTHLY" }, tue), "monthly");
  assert.equal(simpleOf({ ...defaultForm(tue), days: ["MO", "TU"] }, tue), null);
  assert.equal(simpleOf({ ...defaultForm(tue), freq: "DAILY", end: "count" }, tue), null);
});
