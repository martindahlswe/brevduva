// The message list's pure parts (ui/src/mailList.ts): the request for a page, lists kept for coming back to them, a fresh
// first page merged into what is shown, date headings, selecting rows, and what a bulk action does and says.
import { test } from "node:test";
import assert from "node:assert/strict";

(globalThis as any).localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
const m = await import("../src/mailList.ts");
type MessageItem = Parameters<typeof m.rowKey>[0];
type Q = Parameters<typeof m.listQuery>[0];

const item = (id: string, date: string, more: Partial<MessageItem> = {}): MessageItem => ({
  id, uid: id, subject: `s${id}`, fromName: "", fromAddr: "a@x.test", date, seen: true, flagged: false, answered: false, hasAttachments: false, ...more,
});
const keyOf = (i: MessageItem) => m.rowKey(i, false);

test("a folder's pages: only what differs from the defaults, and where to go on from", () => {
  const q: Q = { folderId: "12", accountId: "a", search: null, filter: "all", sort: "date_desc", threadMode: false, preview: false, category: null, unified: false, vip: false };
  assert.equal(m.listQuery(q), "/folders/12/messages?limit=50");
  assert.equal(m.listQuery({ ...q, filter: "unread", sort: "from", threadMode: true, preview: true, category: "updates" }, null, m.LATER_PAGE),
    "/folders/12/messages?limit=150&filter=unread&sort=from&threads=1&preview=1&category=updates");
  assert.equal(m.listQuery({ ...q, folderId: "unified:starred", unified: true }), "/unified/messages?limit=50&scope=starred");
  assert.equal(m.listQuery({ ...q, folderId: "vip", unified: true, vip: true }), "/vips/messages?limit=50");
  // the next page: after the last row, by the value the list is ordered by (the date when there is none)
  assert.equal(m.listQuery(q, { date: "2026-12-01T09:00:00Z", id: "7" }), `/folders/12/messages?limit=50&cursor=${encodeURIComponent('{"v":"2026-12-01T09:00:00Z","id":"7"}')}`);
  assert.equal(m.listQuery({ ...q, sort: "size" }, { v: "1200", date: "2026-12-01T09:00:00Z", id: "7" }, 150),
    `/folders/12/messages?limit=150&sort=size&cursor=${encodeURIComponent('{"v":"1200","id":"7"}')}`);
});

test("a search's pages: the words, where, and older than the last row", () => {
  const search = { q: "från:eva & co", scope: "folder" as const, text: true, onScope: () => {}, onText: () => {}, onClear: () => {} };
  const q: Q = { folderId: "12", accountId: "a", search, filter: "unread", sort: "from", threadMode: true, preview: true, category: null, unified: false, vip: false };
  assert.equal(m.listQuery(q), "/accounts/a/search?q=fr%C3%A5n%3Aeva%20%26%20co&scope=folder&folderId=12&text=1&limit=50");
  assert.equal(m.listQuery({ ...q, search: { ...search, text: false, scope: "all" } }, { date: "2026-12-01T09:00:00+01:00", id: "7" }),
    "/accounts/a/search?q=fr%C3%A5n%3Aeva%20%26%20co&scope=all&folderId=12&limit=50&beforeDate=2026-12-01T09%3A00%3A00%2B01%3A00&beforeId=7");
});

test("a row is its conversation in conversation mode, otherwise its message", () => {
  const i = item("7", "2026-12-01", { threadId: "t1" } as Partial<MessageItem>);
  assert.equal(m.rowKey(i, true), "tt1");
  assert.equal(m.rowKey(i, false), "m7");
  assert.equal(m.rowKey(item("8", "2026-12-01"), true), "m8");
});

test("only lists longer than a page are kept, a few of them, cut at 1000 rows", () => {
  const many = (n: number) => Array.from({ length: n }, (_, i) => item(String(i), "2026-12-01"));
  const next = { date: "2026-11-01", id: "1" };
  m.keepList("/a", many(50), next);
  assert.equal(m.lists.has("/a"), false);
  m.keepList("/a", many(51), next);
  assert.equal(m.lists.get("/a")!.items.length, 51);
  assert.equal(m.lists.get("/a")!.next, next);
  m.keepList("/a", many(10), next); // back to one page: no longer kept
  assert.equal(m.lists.has("/a"), false);
  m.keepList("/big", many(1001), next);
  assert.equal(m.lists.get("/big")!.items.length, 1000);
  assert.equal(m.lists.get("/big")!.next, null); // where to go on from is lost with the cut rows
  for (let i = 0; i < 8; i++) m.keepList(`/l${i}`, many(60), next);
  assert.equal(m.lists.size, 8);
  assert.equal(m.lists.has("/big"), false);
  assert.ok(m.lists.has("/l0") && m.lists.has("/l7"));
  m.lists.clear();
});

test("rows that didn't change stay the same objects, and so does the whole list", () => {
  const a = item("1", "2026-12-03", { labels: ["x"] }), b = item("2", "2026-12-02");
  const cur = [a, b];
  assert.equal(m.reconcile(cur, [{ ...a, labels: ["x"] }, { ...b }]), cur);
  const changed = m.reconcile(cur, [{ ...a, seen: false }, { ...b }]);
  assert.notEqual(changed, cur);
  assert.notEqual(changed[0], a);
  assert.equal(changed[1], b);
  assert.ok(m.sameItem(a, { ...a, labels: ["x"] }));
  assert.ok(!m.sameItem(a, { ...a, labels: ["y"] }));
  assert.ok(!m.sameItem(a, { ...a, preview: "more" })); // a field more
  assert.ok(!m.sameItem(a, { ...a, labels: ["x", "y"] }));
  const fewer = m.reconcile(cur, [a]);
  assert.notEqual(fewer, cur);
  assert.equal(fewer[0], a);
});

test("a fresh first page goes on top: newer rows not in it are gone, older ones stay", () => {
  const rows = ["9", "8", "7", "6", "5", "4"].map((id) => item(id, `2026-12-0${id}`));
  const [r9, r8, r7, r6, r5, r4] = rows as [MessageItem, MessageItem, MessageItem, MessageItem, MessageItem, MessageItem];
  // 8 was deleted elsewhere, 10 arrived; the page reaches down to 6
  const r10 = item("10", "2026-12-10");
  const merged = m.mergeHead(rows, { items: [r10, r9, r7, r6], next: { date: r6.date, id: "6" } }, keyOf, true);
  assert.deepEqual(merged.map((i) => i.id), ["10", "9", "7", "6", "5", "4"]);
  assert.equal(merged[1], r9);
  assert.ok(!merged.includes(r8));
  assert.equal(merged[4], r5);
  // the same date: the higher id is the newer one
  const same = [item("21", "2026-12-01"), item("20", "2026-12-01"), item("19", "2026-12-01")];
  assert.deepEqual(m.mergeHead(same, { items: [same[1]!], next: { date: "2026-12-01", id: "20" } }, keyOf, true).map((i) => i.id), ["20", "19"]);
  // a page that covers the whole folder is the list
  assert.deepEqual(m.mergeHead(rows, { items: [r10, r4], next: null }, keyOf, true).map((i) => i.id), ["10", "4"]);
  // an empty first page: nothing shown is newer than nothing, so nothing stays
  assert.deepEqual(m.mergeHead([r5], { items: [], next: { date: "x", id: "1" } }, keyOf, true), []);
  // another order: only the rows already there are updated
  const other = m.mergeHead(rows, { items: [{ ...r7, seen: false }, r10], next: { date: "", id: "" } }, keyOf, false);
  assert.deepEqual(other.map((i) => i.id), ["9", "8", "7", "6", "5", "4"]);
  assert.equal(other[2]!.seen, false);
});

test("date headings: today, yesterday, this week, last week, this month, then months", () => {
  const now = new Date(2026, 11, 17, 12); // Thursday 17 December 2026
  const at = (mo: number, d: number, h = 9) => new Date(2026, mo - 1, d, h).toISOString();
  assert.equal(m.dateGroup(at(12, 17, 0), now), "Today");
  assert.equal(m.dateGroup(at(12, 16, 23), now), "Yesterday");
  assert.equal(m.dateGroup(at(12, 14), now), "Earlier this week"); // Monday
  assert.equal(m.dateGroup(at(12, 13), now), "Last week");
  assert.equal(m.dateGroup(at(12, 7), now), "Last week");
  assert.equal(m.dateGroup(at(12, 6), now), "Earlier this month");
  assert.equal(m.dateGroup(at(11, 30), now), "November");
  assert.equal(m.dateGroup(new Date(2025, 10, 3).toISOString(), now), "November 2025");
  assert.equal(m.dateGroup("not a date", now), "");
  const entries = m.dateEntries([{ date: at(12, 17) }, { date: at(12, 17, 8) }, { date: at(12, 16) }, { date: at(11, 2) }], now);
  assert.deepEqual(entries, [{ head: "Today" }, { index: 0 }, { index: 1 }, { head: "Yesterday" }, { index: 2 }, { head: "November" }, { index: 3 }]);
  assert.deepEqual(m.dateEntries([], now), []);
});

test("checking rows: a click toggles one; Shift adds the range from the last one clicked", () => {
  const items = ["a", "b", "c", "d", "e"].map((id) => item(id, ""));
  const k = (i: MessageItem) => i.id;
  let s = m.toggledChecks(new Set(), items, k, 1, null, false);
  assert.deepEqual([...s], ["b"]);
  s = m.toggledChecks(s, items, k, 3, 1, true);
  assert.deepEqual([...s].sort(), ["b", "c", "d"]);
  s = m.toggledChecks(s, items, k, 0, 3, true); // backwards
  assert.deepEqual([...s].sort(), ["a", "b", "c", "d"]);
  s = m.toggledChecks(s, items, k, 2, 0, false);
  assert.deepEqual([...s].sort(), ["a", "b", "d"]);
  s = m.toggledChecks(s, items, k, 4, null, true); // Shift with nothing clicked before: one row
  assert.deepEqual([...s].sort(), ["a", "b", "d", "e"]);
  const before = new Set(["x"]);
  m.toggledChecks(before, items, k, 0, null, false);
  assert.deepEqual([...before], ["x"]); // a new set: the old one is left as it was
  assert.deepEqual(m.keysBetween(items, k, 3, 1), ["b", "c", "d"]);
  assert.deepEqual([m.extendTo(5, 4, 1), m.extendTo(5, 0, -1), m.extendTo(5, 2, 1), m.extendTo(0, 0, 1)], [4, 0, 3, 0]);
});

test("what a bulk action looks like on a row before the server has answered", () => {
  const i = item("1", "", { seen: false, unseenCount: 3, labels: ["work"] } as Partial<MessageItem>);
  assert.deepEqual([m.rowAfter(i, "read", "").seen, m.rowAfter(i, "read", "").unseenCount], [true, 0]);
  const unread = m.rowAfter(item("2", ""), "unread", "");
  assert.deepEqual([unread.seen, unread.unseenCount], [false, 1]);
  assert.equal(m.rowAfter(i, "unread", "").unseenCount, 3);
  assert.equal(m.rowAfter(i, "star", "").flagged, true);
  assert.equal(m.rowAfter({ ...i, flagged: true }, "unstar", "").flagged, false);
  assert.deepEqual(m.rowAfter(i, "label", "work").labels, ["work"]);
  assert.deepEqual(m.rowAfter(i, "label", "home").labels, ["work", "home"]);
  assert.deepEqual(m.rowAfter(item("3", ""), "label", "home").labels, ["home"]);
  assert.deepEqual(m.rowAfter(i, "unlabel", "work").labels, []);
  assert.deepEqual(m.rowAfter(item("3", ""), "unlabel", "work").labels, []);
  assert.equal(m.rowAfter(i, "move", ""), i);
  assert.deepEqual((["move", "delete", "spam", "notspam", "snooze", "read", "copy", "label"] as const).map(m.removesRows), [true, true, true, true, true, false, false, false]);
});

test("a bulk action is for messages, or in conversation mode for whole conversations, one account at a time", () => {
  const rows = [item("1", "", { threadId: "t1", accountId: "a" } as Partial<MessageItem>), item("2", "", { accountId: "b" }), item("3", "", { threadId: "t3", accountId: "a" } as Partial<MessageItem>)];
  assert.deepEqual(m.bulkIds(rows, true), { messageIds: ["2"], threadIds: ["t1", "t3"] });
  assert.deepEqual(m.bulkIds(rows, false), { messageIds: ["1", "2", "3"], threadIds: [] });
  const by = m.byAccount([...rows, item("4", "")]);
  assert.deepEqual([...by.keys()], ["a", "b", ""]);
  assert.deepEqual(by.get("a")!.map((r) => r.id), ["1", "3"]);
});

test("what a finished bulk action says", () => {
  const folder = (path: string, specialUse: string | null = null) => ({ id: "f", accountId: "a", path, delimiter: ".", name: path, specialUse, selectable: true, total: 0, unseen: 0, syncing: false, syncError: null });
  const o = { when: () => "tomorrow 08:00" };
  assert.equal(m.bulkDoneText("move", 3, { ...o, target: folder("Archive", "\\Archive") }), "Archived 3 messages");
  assert.equal(m.bulkDoneText("move", 1, { ...o, target: folder("Clients.Acme") }), "Moved 1 message to Clients/Acme");
  assert.equal(m.bulkDoneText("copy", 2, { ...o, target: folder("Projects") }), "Copied 2 messages to Projects");
  assert.equal(m.bulkDoneText("move", 2, o), "Moved 2 messages to ");
  assert.equal(m.bulkDoneText("delete", 2, o), "Moved 2 messages to Trash");
  assert.equal(m.bulkDoneText("delete", 1, { ...o, forever: true }), "Deleted 1 message forever");
  assert.equal(m.bulkDoneText("spam", 1, o), "Reported 1 message as spam");
  assert.equal(m.bulkDoneText("notspam", 4, o), "Moved 4 messages to Inbox");
  assert.equal(m.bulkDoneText("snooze", 2, o), "Snoozed 2 messages until tomorrow 08:00");
  let asked = false;
  assert.equal(m.bulkDoneText("read", 2, { when: () => { asked = true; return ""; } }), "");
  assert.equal(asked, false); // a snooze's time is only worked out for a snooze
  // one message, in a window of its own
  assert.equal(m.oneDoneText("move", { ...o, target: folder("Archive", "\\Archive") }), "Archived");
  assert.equal(m.oneDoneText("move", { ...o, target: folder("Clients.Acme") }), "Moved to Clients/Acme");
  assert.equal(m.oneDoneText("copy", o), "Copied to the folder");
  assert.equal(m.oneDoneText("delete", o), "Moved to Trash");
  assert.equal(m.oneDoneText("delete", { ...o, forever: true }), "Deleted forever");
  assert.equal(m.oneDoneText("snooze", o), "Snoozed until tomorrow 08:00");
  assert.equal(m.oneDoneText("read", o), "");
});

test("the list's heading names every Inbox Inbox, and All inboxes by its own name", () => {
  assert.equal(m.folderLabel({ id: "1", name: "INBOX", specialUse: "\\Inbox" }), "Inbox");
  assert.equal(m.folderLabel({ id: "unified", name: "All inboxes", specialUse: "\\Inbox" }), "All inboxes");
  assert.equal(m.folderLabel({ id: "2", name: "Kunder", specialUse: null }), "Kunder");
});

test("an opened conversation is shown oldest first, or newest first, without changing the list it was given", () => {
  const list = [item("1", "2026-03-01T09:00:00Z"), item("2", "2026-03-02T09:00:00Z"), item("3", "2026-03-03T09:00:00Z")];
  assert.deepEqual(m.inThreadOrder(list, "oldest").map((i) => i.id), ["1", "2", "3"]);
  assert.deepEqual(m.inThreadOrder(list, "newest").map((i) => i.id), ["3", "2", "1"]);
  assert.deepEqual(list.map((i) => i.id), ["1", "2", "3"]);
  assert.deepEqual(m.inThreadOrder([], "newest"), []);
});
