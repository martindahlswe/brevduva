// The smart folders' ids, "Make a filter from this message" and the Tasks view's order and due dates (ui/src/extras.ts).
import { test } from "node:test";
import assert from "node:assert/strict";
import { acrossAccounts, clockOf, dueDay, dueFrom, dueLabel, dueUnder, picksOf, priorityName, smartScope, stepTo, taskGroup, taskOrder, taskWords, tasksShown, type TaskLike } from "../src/extras.ts";

test("smart folders are lists across accounts, as All inboxes is", () => {
  assert.equal(smartScope("unified:starred"), "starred");
  assert.equal(smartScope("unified:unread"), "unread");
  assert.equal(smartScope("unified"), null);
  assert.equal(smartScope("12"), null);
  assert.ok(acrossAccounts("unified") && acrossAccounts("unified:unread"));
  assert.ok(!acrossAccounts("12") && !acrossAccounts(null) && !acrossAccounts("unified:other"));
});

test("a filter from a message offers the sender, the list (or the recipient) and the subject", () => {
  const base = { accountId: "a", from: "news@shop.test", fromName: "Shop", to: [{ name: "Me", address: "me@x.test" }], subject: "Re: Fwd: Big sale", listId: null };
  assert.deepEqual(picksOf(base).map((p) => [p.field, p.value]), [["from", "news@shop.test"], ["to", "me@x.test"], ["subject", "Big sale"]]);
  const list = picksOf({ ...base, listId: "rust-users.lists.example.org" });
  assert.deepEqual(list.map((p) => p.key), ["from", "list", "subject"]);
  assert.deepEqual(list.map((p) => p.op), ["address-is", "contains", "contains"]);
  assert.equal(list[1]!.field, "list-id");
  assert.deepEqual(picksOf({ ...base, from: "", to: null, subject: "  " }), []);
});

const t = (title: string, more: Partial<TaskLike> = {}): TaskLike => ({ title, done: false, due: null, priority: 0, completed: null, ...more });

test("tasks: open ones by due date, then priority and title; done ones last, newest first", () => {
  const list = [
    t("no date"), t("later", { due: "2027-03-01" }), t("soon", { due: "2027-01-02" }), t("timed", { due: "2027-01-02T08:00:00Z" }),
    t("done old", { done: true, completed: "2027-01-01T00:00:00Z" }), t("done new", { done: true, completed: "2027-02-01T00:00:00Z" }),
    t("b urgent", { priority: 1 }), t("a low", { priority: 9 }),
  ].sort(taskOrder);
  assert.deepEqual(list.map((x) => x.title), ["timed", "soon", "later", "b urgent", "a low", "no date", "done new", "done old"]);
});

test("due dates are said plainly", () => {
  const now = new Date(2027, 0, 10, 12, 0, 0);
  const fmt = { date: (d: Date) => `${d.getDate()}/${d.getMonth() + 1}`, time: (d: Date) => `${d.getHours()}h` };
  assert.deepEqual(dueLabel("2027-01-10", now, fmt), { text: "Today", late: false });
  assert.deepEqual(dueLabel("2027-01-11", now, fmt), { text: "Tomorrow", late: false });
  assert.deepEqual(dueLabel("2027-01-03", now, fmt), { text: "Overdue · 3/1", late: true });
  assert.deepEqual(dueLabel(new Date(2027, 0, 10, 9).toISOString(), now, fmt), { text: "Today 9h", late: true });
  assert.deepEqual(dueLabel(new Date(2027, 0, 20, 15).toISOString(), now, fmt), { text: "20/1 15h", late: false });
  assert.equal(dueDay("2027-01-03"), "2027-01-03");
  assert.deepEqual([0, 1, 4, 5, 6, 9].map(priorityName), ["", "High", "High", "Medium", "Low", "Low"]);
});

test("tasks: a list's (or every list's) tasks, those the search finds, in order", () => {
  const tk = (id: string, listId: string, title: string, more: Partial<TaskLike & { note: string; categories: string[] }> = {}) =>
    ({ id, listId, title, note: "", categories: [] as string[], done: false, due: null, priority: 0, completed: null, ...more });
  const all = [tk("1", "home", "Buy milk"), tk("2", "work", "Write report", { due: "2027-01-02" }), tk("3", "work", "Call Bo", { note: "about the Report" }),
    tk("4", "home", "Paint", { categories: ["Summer"], done: true, completed: "2027-01-01T00:00:00Z" })];
  assert.deepEqual(tasksShown(all, null, []).map((x) => x.id), ["2", "1", "3", "4"]);
  assert.deepEqual(tasksShown(all, "work", []).map((x) => x.id), ["2", "3"]);
  assert.deepEqual(tasksShown(all, null, taskWords("  REPORT ")).map((x) => x.id), ["2", "3"]);
  assert.deepEqual(tasksShown(all, null, taskWords("summer paint")).map((x) => x.id), ["4"]);
  assert.deepEqual(tasksShown(all, "home", taskWords("report")), []);
  assert.deepEqual(taskWords(""), []);
});

test("tasks: j and k step through the list, from the first or the last when none is chosen", () => {
  const rows = [{ id: "a" }, { id: "b" }, { id: "c" }];
  assert.equal(stepTo(rows, "a", 1)!.id, "b");
  assert.equal(stepTo(rows, "c", 1)!.id, "c");
  assert.equal(stepTo(rows, "a", -1)!.id, "a");
  assert.equal(stepTo(rows, null, 1)!.id, "a");
  assert.equal(stepTo(rows, "gone", -1)!.id, "c");
  assert.equal(stepTo([], "a", 1), null);
});

test("tasks: a due date from the detail's fields, and its time back", () => {
  assert.equal(dueFrom("", "09:30"), null);
  assert.equal(dueFrom("2027-01-02", ""), "2027-01-02");
  const at = dueFrom("2027-01-02", "09:30")!;
  assert.equal(at, new Date(2027, 0, 2, 9, 30).toISOString());
  assert.equal(clockOf(new Date(at)), "09:30");
  assert.equal(clockOf(new Date(2027, 0, 2, 7, 5)), "07:05");
});

test("tasks: under which heading a due date stands, and what its row then still says", () => {
  // Wednesday noon; the next week starts on Monday the 18th
  const now = new Date(2027, 0, 13, 12), weekEnd = new Date(2027, 0, 18);
  const fmt = { date: (d: Date) => `${d.getDate()}/${d.getMonth() + 1}`, time: (d: Date) => `${d.getHours()}h` };
  const at = (day: number, h: number) => new Date(2027, 0, day, h).toISOString();
  const cases: [string | null, string, string | null][] = [
    ["2027-01-12", "late", "12/1"], [at(12, 9), "late", "12/1 9h"], [at(13, 9), "late", "Today 9h"],
    ["2027-01-13", "today", null], [at(13, 15), "today", "15h"],
    ["2027-01-14", "week", "Tomorrow"], ["2027-01-17", "week", "17/1"], ["2027-01-18", "later", "18/1"], [null, "none", null],
  ];
  for (const [due, group, says] of cases) {
    const g = taskGroup(due, now, weekEnd);
    assert.equal(g, group, String(due));
    if (due) assert.equal(dueUnder(g, due, now, fmt), says, due);
  }
});
