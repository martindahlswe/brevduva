// Replying and forwarding (ui/src/replies.ts): the message quoted or forwarded never brings in a block the composer
// would take as your own HTML signature (shown with its pictures loaded, whatever you allowed for that sender).
import { test } from "node:test";
import assert from "node:assert/strict";
import { forwardAsAttachmentInit, forwardInit, identityOfFolder, readAll, replyInit, replyToListInit, senderFor, withoutSignatureMarks } from "../src/replies.ts";

test("a forwarded message carries no signature mark", () => {
  // the date is written by the app's settings, kept in the window's storage
  (globalThis as any).localStorage ??= { getItem: () => null, setItem: () => {}, removeItem: () => {} };
  const html = '<p>Hi</p><div data-signature="html"><img src="https://tracker.test/p.gif"></div>';
  const m = { subject: "Offer", fromName: "Eva", fromAddr: "eva@z.test", date: "2026-12-01T09:00:00Z", html, text: "", to: [], cc: [], replyTo: [], references: [] } as any;
  const out = forwardInit(m, [], "a").html!;
  assert.ok(!/data-signature/i.test(out.replace(/data-quoted-signature/g, "")), out);
  assert.ok(out.includes("https://tracker.test/p.gif"));
});

test("signature marks are found as an HTML parser finds attributes", () => {
  for (const html of ['<div data-signature="html">', "<div DATA-SIGNATURE='html'>", "<div/data-signature=html>", '<div class="x"data-signature="html">',
    "<div\ndata-signature\n=\nhtml>", "<div data-signature>", "<div data-Signature/>"]) {
    assert.ok(!/[\s/"']data-signature(?=[\s/=>]|$)/i.test(withoutSignatureMarks(html)), html);
  }
  // text that only looks like one stays
  assert.equal(withoutSignatureMarks("<p>data-signature=html</p>"), "<p>data-signature=html</p>");
});

// ---- who a reply goes to and which of your addresses it is sent from ----

(globalThis as any).localStorage ??= { getItem: () => null, setItem: () => {}, removeItem: () => {} };
const ident = (id: string, email: string, more: Record<string, unknown> = {}) => ({ id, email, name: "", isDefault: false, ...more });
const accounts = [
  { id: "a", identities: [ident("i1", "me@x.test", { isDefault: true }), ident("i2", "Sales@x.test"), ident("i3", "team@x.test", { sentFolder: "Shared/team/Sent" })] },
  { id: "b", identities: [ident("j1", "me@y.test")] },
] as any;
const addr = (address: string, name = "") => ({ name, address });
const msg = (more: Record<string, unknown> = {}) => ({
  id: 7, subject: "Plans", fromName: "Eva", fromAddr: "eva@z.test", date: "2026-12-01T09:00:00Z", html: null, text: "Hi\n\nBye",
  to: [addr("me@x.test")], cc: [], replyTo: [], references: ["<r1@z>"], messageId: "<m7@z>", ...more,
}) as any;

test("the address to answer from: the sender's, else a recipient's, else the delivered-to, else the mailbox's, else the default", () => {
  assert.equal(senderFor(msg({ fromAddr: "sales@x.test" }), accounts, "a").identity!.id, "i2");
  assert.equal(senderFor(msg({ fromAddr: "sales@x.test" }), accounts, "a").sentByMe, true);
  assert.equal(senderFor(msg({ to: [addr("x@q.test")], cc: [addr("SALES@x.test")] }), accounts, "a").identity!.id, "i2");
  assert.equal(senderFor(msg({ to: [addr("list@q.test")], deliveredTo: ["sales@x.test"] }), accounts, "a").identity!.id, "i2");
  const team = { path: "Shared/team/INBOX", delimiter: "/", namespace: "other" };
  assert.equal(senderFor(msg({ to: [addr("list@q.test")] }), accounts, "a", team).identity!.id, "i3");
  const r = senderFor(msg({ to: [addr("list@q.test")] }), accounts, "a");
  assert.deepEqual([r.identity!.id, r.sentByMe], ["i1", false]);
  assert.equal(senderFor(msg({ to: [] }), [{ id: "c", identities: [ident("k1", "k@x.test"), ident("k2", "l@x.test")] }] as any, "c").identity!.id, "k1");
  assert.equal(senderFor(msg(), accounts, "nope").identity, undefined);
});

test("a shared mailbox's folder answers from the address whose sent mail is kept in that mailbox", () => {
  const ids = [{ sentFolder: "Shared/team/Sent" }, { sentFolder: "Sent" }, {}];
  assert.equal(identityOfFolder(ids, { path: "Shared/team", delimiter: "/", namespace: "other" }), ids[0]);
  assert.equal(identityOfFolder(ids, { path: "Shared/team/Projects/2026", delimiter: "/", namespace: "shared" }), ids[0]);
  assert.equal(identityOfFolder(ids, { path: "Shared/teamwork", delimiter: "/", namespace: "other" }), undefined);
  assert.equal(identityOfFolder(ids, { path: "Shared/team/x", delimiter: "/", namespace: "personal" }), undefined); // your own folders have none
  assert.equal(identityOfFolder(ids, { path: "Shared/team/x", delimiter: null, namespace: "other" }), undefined);
  assert.equal(identityOfFolder(ids, { path: "Shared/team/x", delimiter: "/" }), undefined);
  assert.equal(identityOfFolder(ids, undefined), undefined);
});

test("a reply goes to the sender (or their Reply-To), quotes the message and continues the thread", () => {
  const r = replyInit(msg({ replyTo: [addr("eva-reply@z.test")] }), accounts, "a", false);
  assert.equal(r.to, "eva-reply@z.test");
  assert.equal(r.cc, "");
  assert.equal(r.identityId, "i1");
  assert.equal(r.subject, "Re: Plans");
  assert.equal(r.inReplyTo, "<m7@z>");
  assert.deepEqual(r.references, ["<r1@z>", "<m7@z>"]);
  assert.equal(r.replyToId, "7");
  assert.equal(r.originalPlain, true);
  assert.equal(r.security, undefined);
  assert.match(r.html!, /^<p><\/p><p>On .*, Eva wrote:<\/p><blockquote><p>Hi<\/p><p>Bye<\/p><\/blockquote>$/);
  assert.equal(replyInit(msg({ subject: "RE: Plans", messageId: null }), accounts, "a", false).subject, "RE: Plans");
  assert.deepEqual(replyInit(msg({ messageId: null }), accounts, "a", false).references, ["<r1@z>"]);
});

test("reply all adds the other recipients, never yourself, each once", () => {
  const m = msg({ to: [addr("me@x.test"), addr("bo@z.test"), addr("eva@z.test")], cc: [addr("me@y.test"), addr("cia@z.test"), addr("bo@z.test"), addr("")] });
  const r = replyInit(m, accounts, "a", true);
  assert.equal(r.to, "eva@z.test");
  assert.equal(r.cc, "bo@z.test, cia@z.test");
});

test("replying to your own sent mail continues with its recipients, not with yourself", () => {
  const m = msg({ fromAddr: "me@x.test", fromName: "Me", to: [addr("bo@z.test"), addr("me@y.test")], cc: [addr("cia@z.test")], replyTo: [addr("me@x.test")] });
  const r = replyInit(m, accounts, "a", true);
  assert.equal(r.to, "bo@z.test");
  assert.equal(r.cc, "cia@z.test");
  // sent only to yourself: back to yourself
  assert.equal(replyInit(msg({ fromAddr: "me@x.test", to: [addr("me@y.test")] }), accounts, "a", false).to, "me@x.test");
});

test("an encrypted conversation stays encrypted, and an HTML message is quoted as HTML", () => {
  const m = msg({ html: '<p>Hi</p><div data-signature="html">sig</div>', security: { encryption: { status: "decrypted", protocol: "pgp" } } });
  const r = replyInit(m, accounts, "a", false);
  assert.deepEqual(r.security, { sign: false, encrypt: true, protocol: "pgp" });
  assert.equal(r.originalPlain, false);
  assert.match(r.html!, /<blockquote><p>Hi<\/p><div data-quoted-signature="html">sig<\/div><\/blockquote>$/);
});

test("a reply to the list goes to its List-Post address only", () => {
  const r = replyToListInit(msg({ listPost: "rust@lists.test", cc: [addr("bo@z.test")] }), accounts, "a");
  assert.equal(r.to, "rust@lists.test");
  assert.equal(r.cc, "");
  assert.equal(r.subject, "Re: Plans");
  assert.equal(replyToListInit(msg(), accounts, "a").to, "");
});

test("a forward keeps the subject's Fwd once and names the original's sender, date and subject", () => {
  const f = forwardInit(msg({ subject: "Fw: Plans" }), accounts, "a");
  assert.equal(f.subject, "Fw: Plans");
  assert.equal(f.identityId, "i1");
  assert.match(f.html!, /---------- Forwarded message ----------<br>From: Eva &lt;eva@z\.test&gt;<br>Date: .*<br>Subject: Fw: Plans<\/p><p>Hi<\/p><p>Bye<\/p>$/);
  assert.equal(forwardInit(msg(), accounts, "a").subject, "Fwd: Plans");
});

test("a forward of an encrypted message starts out encrypted, as a reply does", () => {
  const encrypted = (protocol: string, status = "decrypted") => msg({ security: { encryption: { status, protocol } } });
  const pgp = { sign: false, encrypt: true, protocol: "pgp" };
  assert.deepEqual(forwardInit(encrypted("pgp"), accounts, "a").security, pgp);
  assert.deepEqual(forwardAsAttachmentInit([{ id: "7", subject: "x" }] as any, accounts, "a", encrypted("pgp")).security, pgp);
  // several at once: one encrypted among them is enough
  const items = [{ id: "7", subject: "x" }, { id: "8", subject: "y" }] as any;
  const many = forwardAsAttachmentInit(items, accounts, "a", undefined, undefined, [msg(), encrypted("smime")]);
  assert.deepEqual(many.security, { sign: false, encrypt: true, protocol: "smime" });
  assert.equal(many.identityId, undefined);
  // mail that did not come encrypted asks for nothing
  assert.equal(forwardInit(msg(), accounts, "a").security, undefined);
  assert.equal(forwardAsAttachmentInit(items, accounts, "a", undefined, undefined, [msg(), msg()]).security, undefined);
});

test("messages to forward are all read, a few at a time; one that can't be read is left out", async () => {
  let now = 0, most = 0;
  const got = await readAll(Array.from({ length: 10 }, (_, i) => ({ id: String(i) })), async (id) => {
    most = Math.max(most, ++now);
    await new Promise((r) => setTimeout(r, 1));
    now--;
    if (id === "3") throw new Error("gone");
    return msg({ id });
  });
  assert.deepEqual(got.map((m) => String(m.id)).sort(), ["0", "1", "2", "4", "5", "6", "7", "8", "9"]);
  assert.equal(most, 4);
});

test("messages forwarded as attachments go as .eml files, the subject from the one message or the count", () => {
  const items = [{ id: "7", subject: "Plans/2026", size: 1200 }, { id: "8", subject: "", size: undefined }] as any;
  const one = forwardAsAttachmentInit(items.slice(0, 1), accounts, "a");
  assert.equal(one.subject, "Fwd: Plans/2026");
  assert.equal(one.identityId, undefined);
  assert.deepEqual(one.attachments, [{ id: "msg:7", filename: "Plans_2026.eml", contentType: "message/rfc822", size: 1200 }]);
  assert.equal(forwardAsAttachmentInit([{ id: "9", subject: "FWD: x" }] as any, accounts, "a").subject, "FWD: x");
  const two = forwardAsAttachmentInit(items, accounts, "a", msg({ to: [addr("sales@x.test")] }));
  assert.equal(two.subject, "Fwd: 2 messages");
  assert.equal(two.identityId, "i2");
  assert.deepEqual(two.attachments!.map((a) => a.filename), ["Plans_2026.eml", "message.eml"]);
});
