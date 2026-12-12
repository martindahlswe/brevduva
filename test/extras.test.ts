// The smart folders' ids, "Make a filter from this message" and the Tasks view's order and due dates (ui/src/extras.ts).
import { test } from "node:test";
import assert from "node:assert/strict";
import { acrossAccounts, dueDay, dueLabel, picksOf, priorityName, smartScope, taskOrder, type TaskLike } from "../ui/src/extras.ts";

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
