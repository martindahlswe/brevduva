// What the message list's commands do (ui/src/mailActs.ts): Delete, and Delete forever (Shift+Delete), which skips Trash.
import { test } from "node:test";
import assert from "node:assert/strict";
import type { MessageItem } from "../src/api.ts";
import { mailActs, type MailState } from "../src/mailActs.ts";

const row = (id: string): MessageItem => ({ id, uid: id, subject: id, fromName: "", fromAddr: "a@x.test", date: "2026-12-17T14:00:00Z", seen: true, flagged: false, answered: false, hasAttachments: false, folderId: "1" });

/** The commands for a list of two with the first open, and what they asked the list to do. */
function acts(over: Partial<MailState> = {}) {
  const done: unknown[] = [];
  const items = [row("a"), row("b")];
  const say = (name: string) => (...args: unknown[]) => { done.push([name, ...args]); };
  const s = {
    items, curIndex: 0, selection: { threadId: null, messageId: "a" }, anyChecked: false, selectedItems: [],
    may: { remove: true, flag: true, seen: true, mute: true, junk: true, archive: true, fileAway: true },
    inJunk: false, inTrash: false, threadPref: false, scroller: null,
    do: { bulk: say("bulk"), askDelete: say("askDelete"), confirmDelete: say("confirmDelete") },
    ...over,
  } as unknown as MailState;
  return { a: mailActs(s), done, items };
}

test("Delete moves to Trash at once; Delete forever asks, and says it is for good", () => {
  const { a, done, items } = acts();
  a.delete!.run();
  a.deleteForever!.run();
  assert.deepEqual(done, [["bulk", "delete", [items[0]]], ["confirmDelete", [items[0]], true]]);
});

test("Delete forever takes the checked messages when some are checked", () => {
  const { a, done } = acts({ anyChecked: true, selectedItems: [row("b")] });
  a.deleteForever!.run();
  assert.deepEqual(done, [["confirmDelete", undefined, true]]); // (the list's own selection, which may be the whole folder)
});

test("Delete forever: nothing without a message or the right to delete, and one line in the palette in Trash", () => {
  assert.equal(acts({ selection: null }).a.deleteForever!.ok, false);
  assert.equal(acts({ may: { remove: false, flag: true, seen: true, mute: true, junk: true, archive: true, fileAway: true } }).a.deleteForever!.ok, false);
  const trash = acts({ inTrash: true }).a;
  assert.deepEqual([trash.deleteForever!.ok, trash.deleteForever!.hide], [true, true]);
});
