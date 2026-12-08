import { test } from "node:test";
import assert from "node:assert/strict";
import { countName, menuBarView, parseMenuBarState, type MenuBarState } from "../src/menubar.ts";

// a fixed day in local time, and a clock that writes HH:MM in local time
const at = (h: number, m = 0, day = 8) => new Date(2026, 11, day, h, m).getTime();
const iso = (t: number) => new Date(t).toISOString();
const clock = (t: number) => { const d = new Date(t); return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`; };
const ev = (id: string, title: string, s: number, e: number, more: object = {}) => ({ id, title, start: iso(s), end: iso(e), joinable: false, ...more });
const state: MenuBarState = {
  mail: [{ accountId: "a1", name: "Work", unread: 3 }, { accountId: "a2", name: "Personal", unread: 1 }],
  events: [
    ev("e1", "Weekly standup", at(10), at(10, 30), { where: "Microsoft Teams meeting", joinable: true }),
    ev("e2", "Design review", at(13), at(14)),
    ev("e3", "1:1 with Ada", at(15, 30), at(16)),
    ev("e4", "Planning", at(9, 0, 9), at(10, 0, 9)),
  ],
};
const labels = (v: ReturnType<typeof menuBarView>) => v.lines.map((l) => ("separator" in l ? "---" : l.label));

test("the next meeting counts down in the last hour, with the unread count in the menu bar and the tooltip", () => {
  const v = menuBarView(state, at(9, 48), clock);
  assert.equal(v.title, "4 · Weekly standup in 12 min");
  assert.equal(v.tooltip, "Brevduva · 4 unread · Weekly standup in 12 min");
  assert.equal(v.unread, 4);
  assert.deepEqual(labels(v), [
    "In 12 min · 10:00–10:30", "Weekly standup", "Microsoft Teams meeting", "Join Meeting",
    "---", "Later Today", "13:00   Design review", "15:30   1:1 with Ada",
    "---", "Mail", "Work — 3 unread", "Personal — 1 unread", "New Message", "New Event",
  ]);
  const join = v.lines.find((l) => "label" in l && l.label === "Join Meeting");
  assert.deepEqual(join && "action" in join ? join.action : null, { kind: "join", id: "e1" });
  assert.equal(v.refreshAt, at(9, 49)); // the next minute of the countdown
});

test("a meeting going on says now until it ends; one further off says when; tomorrow's are not in the menu bar", () => {
  const going = menuBarView(state, at(10, 5), clock);
  assert.equal(going.title, "4 · Weekly standup now");
  assert.equal(labels(going)[0], "Now · until 10:30");
  assert.equal(going.refreshAt, at(10, 30));

  const later = menuBarView(state, at(11), clock);
  assert.equal(later.title, "4 · Design review at 13:00");
  assert.equal(labels(later)[0], "Today · 13:00–14:00");
  assert.equal(later.refreshAt, at(12)); // when its countdown starts

  const evening = menuBarView({ ...state, mail: [] }, at(18), clock);
  assert.equal(evening.title, ""); // nothing unread, nothing more today
  assert.deepEqual(labels(evening).slice(0, 2), ["Tomorrow · 09:00–10:00", "Planning"]);
  assert.equal(evening.tooltip, "Brevduva");
});

test("no meetings, no state, long names, and the count images", () => {
  const none = menuBarView({ mail: [{ accountId: "a1", name: "Work", unread: 0 }], events: [] }, at(9), clock);
  assert.deepEqual(labels(none), ["No more meetings today", "---", "Mail", "Work", "New Message", "New Event"]);
  assert.equal(menuBarView(null, at(9), clock).unread, 0);
  const long = menuBarView({ mail: [], events: [ev("x", "Quarterly business review with the whole team", at(9, 30), at(10))] }, at(9), clock);
  assert.equal(long.title, "Quarterly business… in 30 min");
  assert.deepEqual([0, 1, 9, 10, 250].map(countName), [null, "1", "9", "9plus", "9plus"]);
});

test("what the page sends is checked", () => {
  assert.equal(parseMenuBarState(null), null);
  assert.equal(parseMenuBarState({ mail: "x", events: [] }), null);
  const s = parseMenuBarState({
    mail: [{ accountId: "a1", name: " Work\n", unread: 2.7 }, { name: "no id", unread: 1 }, { accountId: "a2", unread: "x" }],
    events: [{ id: "e1", title: "  A\tmeeting ", start: "2026-12-08T10:00:00Z", end: "2026-12-08T10:30:00Z", joinable: "yes" }, { id: "e2", start: "soon", end: "later" }],
  });
  assert.deepEqual(s, {
    mail: [{ accountId: "a1", name: "Work", unread: 2 }],
    events: [{ id: "e1", title: "A meeting", start: "2026-12-08T10:00:00Z", end: "2026-12-08T10:30:00Z", joinable: false }],
  });
});
