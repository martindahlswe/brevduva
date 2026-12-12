// The command palette's matching and order (ui/src/fuzzy.ts).
import { test } from "node:test";
import assert from "node:assert/strict";
import { fuzzyMatch, rank, remember } from "../ui/src/fuzzy.ts";

const titles = (r: { item: { title: string } }[]) => r.map((x) => x.item.title);
const it = (title: string, words?: string) => ({ key: title, title, words });

test("the letters typed, in order, anywhere in the name; case and accents do not matter", () => {
  assert.ok(fuzzyMatch("arc", "Archive"));
  assert.ok(fuzzyMatch("ARC", "archive"));
  assert.ok(fuzzyMatch("mvt", "Move to…"));
  assert.ok(fuzzyMatch("ko", "Kö"));
  assert.ok(fuzzyMatch("kö", "Ko"));
  assert.equal(fuzzyMatch("xyz", "Archive"), null);
  assert.equal(fuzzyMatch("evihcra", "Archive"), null); // order matters
  assert.equal(fuzzyMatch("archives", "Archive"), null);
});

test("every word must match, in any order", () => {
  assert.ok(fuzzyMatch("to move", "Move to…"));
  assert.equal(fuzzyMatch("move zz", "Move to…"), null);
  assert.deepEqual(fuzzyMatch("   ", "Archive"), { score: 0, indices: [] });
});

test("the matched letters are given for highlighting", () => {
  assert.deepEqual(fuzzyMatch("arc", "Archive")!.indices, [0, 1, 2]);
  // at the starts of words: the R of "Reply", the a of "all"
  assert.deepEqual(fuzzyMatch("ra", "Reply all")!.indices, [0, 6]);
  assert.deepEqual(fuzzyMatch("gti", "Go to Inbox")!.indices, [0, 3, 6]);
});

test("starts of words and letters together count more than scattered ones", () => {
  const a = fuzzyMatch("inb", "Inbox")!.score, b = fuzzyMatch("inb", "Find in Bin")!.score;
  assert.ok(a > b);
  const word = fuzzyMatch("ma", "Mark as read")!.score, mid = fuzzyMatch("ma", "Format")!.score;
  assert.ok(word > mid);
  // a shorter name is a closer match
  assert.ok(fuzzyMatch("sent", "Sent")!.score > fuzzyMatch("sent", "Sent items of last year")!.score);
});

test("ranking: best first, ties in the given order, other words count less than the title", () => {
  const items = [it("Mark as unread"), it("Mark as read"), it("Archive"), it("Delete", "trash remove"), it("Trash")];
  assert.deepEqual(titles(rank(items, "read")), ["Mark as read", "Mark as unread"]);
  assert.deepEqual(titles(rank(items, "trash")), ["Trash", "Delete"]);
  assert.deepEqual(titles(rank(items, "zzz")), []);
  // no query: everything, in the given order
  assert.deepEqual(titles(rank(items, "")), items.map((i) => i.title));
});

test("recent choices come first, the latest first", () => {
  const items = [it("Archive"), it("Reply"), it("Forward"), it("Reply all")];
  assert.deepEqual(titles(rank(items, "", ["Forward", "Reply"])), ["Forward", "Reply", "Archive", "Reply all"]);
  // with a query they move up among what matches
  assert.deepEqual(titles(rank(items, "rep", [])), ["Reply", "Reply all"]);
  assert.deepEqual(titles(rank(items, "rep", ["Reply all"])), ["Reply all", "Reply"]);
  // but something that does not match is not shown for being recent
  assert.deepEqual(titles(rank(items, "arch", ["Reply all"])), ["Archive"]);
});

test("remembering a choice puts it first, once, and keeps the list short", () => {
  assert.deepEqual(remember(["a", "b", "c"], "b"), ["b", "a", "c"]);
  assert.deepEqual(remember(["a", "b"], "z", 2), ["z", "a"]);
});

test("the other words find a thing only by the starts of words", () => {
  const items = [it("Write a new message", "new message compose"), it("Delete", "trash remove")];
  assert.deepEqual(titles(rank(items, "acme")), []);
  assert.deepEqual(titles(rank(items, "tras")), ["Delete"]);
  assert.deepEqual(titles(rank(items, "comp")), ["Write a new message"]);
});
