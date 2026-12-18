import { test } from "node:test";
import assert from "node:assert/strict";
import { from12, hourOptions, minuteOptions, pad2, parseHM, to12, toHM, withHour } from "../ui/src/clockTime.ts";

/** The time picker of quiet hours, events and tasks (ui/src/clockTime.ts, TimePicker.tsx): it shows the app's clock, and keeps "HH:MM". */

test("the stored value is read and written as HH:MM on a 24-hour clock", () => {
  assert.deepEqual(parseHM("18:00"), { h: 18, m: 0 });
  assert.deepEqual(parseHM("07:05"), { h: 7, m: 5 });
  assert.deepEqual(parseHM("7:05"), { h: 7, m: 5 });
  assert.deepEqual(parseHM("23:59:00"), { h: 23, m: 59 });
  for (const bad of ["", "24:00", "12:60", "6 PM", "18.00"]) assert.equal(parseHM(bad), null, bad);
  assert.equal(toHM(7, 5), "07:05");
  assert.equal(toHM(0, 0), "00:00");
  assert.equal(toHM(23, 45), "23:45");
});

test("a 24-hour clock offers 00–23 and no AM/PM", () => {
  const hours = hourOptions(false);
  assert.equal(hours.length, 24);
  assert.deepEqual([hours[0], hours[23]], [0, 23]);
  assert.deepEqual(hours.map(pad2).slice(0, 2), ["00", "01"]);
});

test("a 12-hour clock offers 12, 1–11 and round-trips every hour through AM/PM", () => {
  assert.deepEqual(hourOptions(true), [12, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
  assert.deepEqual(to12(0), { h12: 12, pm: false }, "midnight is 12 AM");
  assert.deepEqual(to12(12), { h12: 12, pm: true }, "noon is 12 PM");
  assert.deepEqual(to12(18), { h12: 6, pm: true });
  assert.deepEqual(to12(8), { h12: 8, pm: false });
  for (let h = 0; h < 24; h++) { const { h12, pm } = to12(h); assert.equal(from12(h12, pm), h); }
  // switching 6 PM to AM gives 6 in the morning; 12 AM to PM gives noon
  assert.equal(from12(6, false), 6);
  assert.equal(from12(12, true), 12);
});

test("minutes come every 5, with an odd one already set kept", () => {
  assert.deepEqual(minuteOptions(0), [0, 5, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55]);
  assert.deepEqual(minuteOptions(7).slice(0, 4), [0, 5, 7, 10]);
  assert.equal(minuteOptions(7).length, 13);
});

test("choosing an hour keeps the minutes and AM/PM, and from no time starts on the hour in the morning", () => {
  assert.equal(withHour("18:30", 9, false), "09:30");
  assert.equal(withHour("18:30", 9, true), "21:30", "6:30 PM → 9:30 PM");
  assert.equal(withHour("06:15", 12, true), "00:15", "12 AM is midnight");
  assert.equal(withHour("", 8, true), "08:00", "a task's optional time: 8 → 8:00 AM");
  assert.equal(withHour("", 17, false), "17:00");
});
