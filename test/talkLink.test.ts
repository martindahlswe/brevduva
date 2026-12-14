import { test } from "node:test";
import assert from "node:assert/strict";
import { mayManageConversation } from "../ui/src/talkLink.ts";

/** The calendar offers to delete or change a Talk conversation with an event only when Talk made it for an event. */

test("only a conversation made for an event is deleted or changed with it", () => {
  const room = { canDelete: true, canModerate: true };
  // a conversation the event's text merely links to: left alone, whatever you may do with it in Talk
  assert.equal(mayManageConversation({ ...room, eventRoom: false }, "delete"), false);
  assert.equal(mayManageConversation({ ...room, eventRoom: false }, "moderate"), false);
  assert.equal(mayManageConversation(room, "delete"), false);
  assert.equal(mayManageConversation({ ...room, eventRoom: true }, "delete"), true);
  assert.equal(mayManageConversation({ ...room, eventRoom: true }, "moderate"), true);
  assert.equal(mayManageConversation({ eventRoom: true, canDelete: false, canModerate: true }, "delete"), false);
  assert.equal(mayManageConversation(null, "delete"), false);
});
