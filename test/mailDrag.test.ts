// Dropping messages onto a folder (ui/src/mailDrag.ts): only a drag this window started moves anything, and only its
// messages and conversations.
import { test } from "node:test";
import assert from "node:assert/strict";
import { BULK, MESSAGE, droppedMail, endMailDrag, mailDropAllowedIn, startMailDrag } from "../ui/src/mailDrag.ts";

const drop = (data: Record<string, string>) => (type: string) => data[type] ?? "";

test("a drop that no drag of this window started moves nothing", () => {
  endMailDrag();
  assert.equal(droppedMail(drop({ [MESSAGE]: "42" })), null);
  assert.equal(droppedMail(drop({ [BULK]: JSON.stringify({ scope: "folder", folderId: "1" }) })), null);
});

test("a drop must carry exactly what this window's drag carries", () => {
  const ours = JSON.stringify({ messageIds: ["7", "8"], threadIds: [], folderId: "1" });
  startMailDrag(BULK, ours);
  // another page's drag with the same type and its own data, or a message id in place of the selection
  assert.equal(droppedMail(drop({ [BULK]: JSON.stringify({ scope: "folder", folderId: "1", messageIds: ["7"] }) })), null);
  assert.equal(droppedMail(drop({ [MESSAGE]: "7" })), null);
  assert.deepEqual(droppedMail(drop({ [BULK]: ours })), { messageIds: ["7", "8"], threadIds: [], folderId: "1" });
  endMailDrag();
  assert.equal(droppedMail(drop({ [BULK]: ours })), null);
  startMailDrag(MESSAGE, "9");
  assert.deepEqual(droppedMail(drop({ [MESSAGE]: "9" })), { messageIds: ["9"], threadIds: [] });
  endMailDrag();
});

test("only messages and conversations are taken from a drag", () => {
  startMailDrag(BULK, JSON.stringify({ messageIds: ["7", 3], threadIds: ["t1"], folderId: "1", scope: "folder", unreadOnly: true }));
  assert.deepEqual(droppedMail(drop({ [BULK]: JSON.stringify({ messageIds: ["7", 3], threadIds: ["t1"], folderId: "1", scope: "folder", unreadOnly: true }) })),
    { messageIds: ["7"], threadIds: ["t1"], folderId: "1" });
  endMailDrag();
});

test("messages are dropped only on folders of their own account", () => {
  startMailDrag(MESSAGE, "9", "a1");
  assert.equal(mailDropAllowedIn("a1"), true);
  assert.equal(mailDropAllowedIn("a2"), false);
  startMailDrag(BULK, JSON.stringify({ messageIds: ["1", "2"] }), null); // from several accounts (All inboxes)
  assert.equal(mailDropAllowedIn("a1"), false);
  startMailDrag(MESSAGE, "9"); // a drag that does not say
  assert.equal(mailDropAllowedIn("a2"), true);
  endMailDrag();
});
