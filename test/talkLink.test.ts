import { test } from "node:test";
import assert from "node:assert/strict";
import { isTalkLink, mayManageConversation, talkLinkIn } from "../ui/src/talkLink.ts";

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


/** Talk links are found in event text as before: only on your own Nextcloud, ending at the conversation (or message). */
test("a Talk link is found in event text, on your own Nextcloud only", () => {
  const base = "https://cloud.example.org/nc";
  const at = (t: string) => talkLinkIn(base, t);
  assert.equal(at("Join: https://cloud.example.org/nc/call/abcd1234."), "https://cloud.example.org/nc/call/abcd1234");
  assert.equal(at("(https://cloud.example.org/nc/index.php/call/abcd1234#message_12)"), "https://cloud.example.org/nc/index.php/call/abcd1234#message_12");
  assert.equal(at("https://cloud.example.org/nc/call/abcd1234/more https://cloud.example.org/nc/call/wxyz9876"), "https://cloud.example.org/nc/call/wxyz9876");
  assert.equal(at("https://elsewhere.example/nc/call/abcd1234"), null);
  assert.equal(at("https:///call/abcd1234"), null);
  assert.equal(at("https://cloud.example.org/nc/call/abc"), null);
  assert.equal(talkLinkIn(base, null, undefined, "x", "<https://cloud.example.org/nc/call/AbCd1234>"), "https://cloud.example.org/nc/call/AbCd1234");
});

/** Crafted event text (a long run with many web addresses in it and no call part) is read in milliseconds. */
test("crafted event text does not keep the Talk link search busy", () => {
  const base = "https://cloud.example.org/nc";
  const texts = ["https://".repeat(50_000), "https://a/".repeat(40_000) + "call/ab", "http://x" + "/call/abc/".repeat(40_000)];
  const start = performance.now();
  for (const t of texts) assert.equal(talkLinkIn(base, t), null);
  assert.ok(performance.now() - start < 500, `${performance.now() - start} ms`);
});

test("with several Nextclouds, a Talk link on any of them is the user's own", () => {
  const bases = ["https://cloud.example.com", "https://nc.other.example/sub"];
  assert.equal(talkLinkIn(bases, "Join https://nc.other.example/sub/call/abc123"), "https://nc.other.example/sub/call/abc123");
  assert.equal(talkLinkIn(bases, "https://cloud.example.com/call/xyz12"), "https://cloud.example.com/call/xyz12");
  assert.equal(talkLinkIn(bases, "https://nc.other.example/call/abc123"), null);
  assert.equal(talkLinkIn([], "https://cloud.example.com/call/xyz12"), null);
  assert.ok(isTalkLink("https://nc.other.example/sub/call/abc123", bases));
});
