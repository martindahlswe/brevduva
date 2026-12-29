// Writing a message (ui/src/Compose.tsx): what is sent (sender, recipients, subject, text, quote, attachments), and
// when Send stays off or asks first. Rich text goes through the real editor (TipTap); plain text through its text box.
import { test } from "node:test";
import assert from "node:assert/strict";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import type { AccountSummary } from "../../shared/src/index.ts";
import { Compose, type ComposeInit, type SentInfo } from "../../src/Compose.tsx";
import { forwardInit } from "../../src/replies.ts";
import { absent, mockApi, show, writes, type Call, type Routes } from "./helpers.tsx";

const identity = (id: string, email: string, more = {}) => ({ id, accountId: "acc1", name: "Me", email, isDefault: false, signatureHtml: "", signatureText: "", signatureIsHtml: false, replyTo: "", ...more });
const ACCOUNTS: AccountSummary[] = [{
  id: "acc1", name: "Work", email: "me@example.com", indexBodies: false, supportsAcl: false, createdAt: "2026-01-01T00:00:00Z",
  imap: { host: "imap.example.com", port: 993, security: "tls", username: "me" }, smtp: { host: "smtp.example.com", port: 465, security: "tls", username: "me" },
  identities: [identity("id1", "me@example.com", { isDefault: true }), identity("id2", "sales@example.com", { name: "Sales", signatureText: "Sales team" })],
}];

function compose(init: ComposeInit, routes: Routes = {}) {
  const calls = mockApi({ "/templates": [], "POST /accounts/acc1/send": { queued: true, outboxId: "o1" }, ...routes });
  const sent: SentInfo[] = [];
  let closed = 0;
  show(<Compose accounts={ACCOUNTS} init={init} undoSeconds={10} onSent={(s) => sent.push(s)} onClose={() => closed++} onChanged={() => {}} />);
  return { calls, sent, closed: () => closed, sends: () => writes(calls).filter((c) => c.path.endsWith("/send")) };
}
const to = () => screen.getByRole("textbox", { name: "To" });
const sendButton = () => screen.getByRole("button", { name: /^Send$|Sending…|Uploading…/ }) as HTMLButtonElement;
const plainBody = () => screen.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
const addTo = (address: string) => { fireEvent.change(to(), { target: { value: address } }); fireEvent.keyDown(to(), { key: "Enter" }); };
const typeBody = (text: string) => { plainBody().value = text; fireEvent.input(plainBody()); };

test("a plain-text message sends its sender, recipients, subject and text", async () => {
  const c = compose({ plain: true });
  addTo("anna@example.com");
  fireEvent.click(screen.getByRole("button", { name: "Cc / Bcc" }));
  fireEvent.change(screen.getByRole("textbox", { name: "Cc" }), { target: { value: "Bo <bo@example.com>," } });
  fireEvent.change(screen.getByRole("textbox", { name: "Bcc" }), { target: { value: "cy@example.com," } });
  fireEvent.change(screen.getByRole("textbox", { name: "Subject" }), { target: { value: "Lunch" } });
  typeBody("Noon on Friday?");
  fireEvent.click(sendButton());
  await waitFor(() => assert.equal(c.closed(), 1));
  assert.deepEqual(c.sends()[0]!.body, {
    identityId: "id1", to: ["anna@example.com"], cc: ["Bo <bo@example.com>"], bcc: ["cy@example.com"], subject: "Lunch", text: "Noon on Friday?",
    references: [], attachments: [], delaySeconds: 10, readReceipt: false,
  });
  assert.equal(c.sent[0]!.outboxId, "o1");
  assert.equal(c.sent[0]!.delay, 10);
});

test("Send stays off until there is someone to send to", () => {
  compose({ plain: true });
  assert.ok(sendButton().disabled);
  fireEvent.change(screen.getByRole("textbox", { name: "Subject" }), { target: { value: "Hello" } });
  assert.ok(sendButton().disabled);
  addTo("anna@example.com");
  assert.ok(!sendButton().disabled);
});

test("Save draft is off until something is written, and again once it is saved", async () => {
  const c = compose({ plain: true }, { "POST /accounts/acc1/drafts": { uid: 7 } });
  const save = () => screen.getByRole("button", { name: "Save draft" }) as HTMLButtonElement;
  assert.ok(save().disabled);
  typeBody("Noon?");
  assert.ok(!save().disabled);
  fireEvent.click(save());
  await waitFor(() => assert.ok(save().disabled));
  assert.equal(writes(c.calls).filter((x) => x.path.endsWith("/drafts")).length, 1);
  typeBody("Noon on Friday?");
  assert.ok(!save().disabled);
});

test("a reply can be kept as a draft before anything is written in it", () => {
  compose({ plain: true, to: "anna@example.com", subject: "Re: Lunch" });
  assert.ok(!(screen.getByRole("button", { name: "Save draft" }) as HTMLButtonElement).disabled);
});

test("a wrong address stops the message, saying which", async () => {
  const c = compose({ plain: true, to: "anna@example.com, anna(at)example.com", subject: "Hi" });
  fireEvent.click(sendButton());
  await screen.findByText("“anna(at)example.com” is not a valid address. Fix or remove it before sending.");
  assert.deepEqual(c.sends(), []);
});

test("no subject: asked first, and Go back sends nothing", async () => {
  const c = compose({ plain: true, to: "anna@example.com" });
  fireEvent.click(sendButton());
  const dialog = await screen.findByRole("dialog", { name: "Send without a subject?" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Go back" }));
  await waitFor(() => absent(screen.queryByRole("dialog", { name: "Send without a subject?" })));
  assert.deepEqual(c.sends(), []);
  fireEvent.click(sendButton());
  fireEvent.click(within(await screen.findByRole("dialog", { name: "Send without a subject?" })).getByRole("button", { name: "Send anyway" }));
  await waitFor(() => assert.equal(c.sends().length, 1));
  assert.equal(c.sends()[0]!.body.subject, "");
});

test("mentioning an attachment with none attached asks first", async () => {
  const c = compose({ plain: true, to: "anna@example.com", subject: "Report" });
  typeBody("See the attached report.");
  fireEvent.click(sendButton());
  const dialog = await screen.findByRole("dialog", { name: "Send without an attachment?" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Send anyway" }));
  await waitFor(() => assert.equal(c.sends().length, 1));
});

test("a reply sends its quote, and the headers that keep the conversation together", async () => {
  const init: ComposeInit = {
    accountId: "acc1", identityId: "id1", to: "anna@example.com", subject: "Re: Plan", inReplyTo: "<m1@example.com>", references: ["<m0@example.com>", "<m1@example.com>"],
    html: "<p></p><p>On Monday, Anna wrote:</p><blockquote><p>Shall we meet?</p></blockquote>", replyToId: "m1", plain: false,
  };
  const c = compose(init);
  // the real editor, with the quote in it
  await waitFor(() => assert.ok(document.querySelector(".ProseMirror blockquote")));
  assert.equal(document.querySelector(".ProseMirror blockquote")!.textContent, "Shall we meet?");
  fireEvent.click(sendButton());
  await waitFor(() => assert.equal(c.sends().length, 1));
  const body = c.sends()[0]!.body;
  assert.equal(body.inReplyTo, "<m1@example.com>");
  assert.deepEqual(body.references, ["<m0@example.com>", "<m1@example.com>"]);
  assert.deepEqual(body.to, ["anna@example.com"]);
  assert.match(body.html, /<p>On Monday, Anna wrote:<\/p><blockquote><p>Shall we meet\?<\/p><\/blockquote>/);
  assert.match(body.text, /Shall we meet\?/);
});

test("a plain-text reply quotes with “>”", async () => {
  const c = compose({ to: "anna@example.com", subject: "Re: Plan", plain: true, html: "<p></p><p>On Monday, Anna wrote:</p><blockquote><p>Shall we meet?</p></blockquote>" });
  assert.match(plainBody().value, /On Monday, Anna wrote:\n+> Shall we meet\?/);
  fireEvent.click(sendButton());
  await waitFor(() => assert.equal(c.sends().length, 1));
  assert.match(c.sends()[0]!.body.text, /> Shall we meet\?/);
  assert.equal(c.sends()[0]!.body.html, undefined, "plain text has no HTML part");
});

test("a forward keeps its files: listed with their size, sent by reference, and one can be taken out", async () => {
  const c = compose({ plain: true, to: "anna@example.com", subject: "Fwd: Plan", attachments: [
    { id: "up1", filename: "plan.pdf", contentType: "application/pdf", size: 2 * 1048576 + 1 },
    { id: "msg:m9", filename: "Original.eml", contentType: "message/rfc822", size: 5000 },
    { id: "up2", filename: "notes.txt", contentType: "text/plain", size: 100 },
  ] }, { "DELETE /uploads/up2": undefined });
  const list = document.querySelector(".att-list")!;
  assert.deepEqual([...list.querySelectorAll(".att")].map((a) => `${a.querySelector(".att-name")!.textContent} ${a.querySelector(".hint")!.textContent}`),
    ["plan.pdf 2.0 MB", "Original.eml 5 KB", "notes.txt 1 KB"]);
  fireEvent.click(screen.getByRole("button", { name: "Remove notes.txt" }));
  fireEvent.click(sendButton());
  await waitFor(() => assert.equal(c.sends().length, 1));
  assert.deepEqual(c.sends()[0]!.body.attachments, [{ uploadId: "up1", filename: "plan.pdf" }, { messageId: "m9", filename: "Original.eml" }]);
  assert.ok(writes(c.calls).some((x: Call) => x.method === "DELETE" && x.path === "/uploads/up2"));
});

/** Uploads go through XMLHttpRequest (for their progress): this one is answered by the test, never by a network. */
function fakeUploads() {
  const pending: { done: (r: object) => void; fail: () => void; name: string; headers: Record<string, string> }[] = [];
  class FakeXhr {
    upload = { onprogress: null as null | ((e: object) => void) };
    headers: Record<string, string> = {};
    setRequestHeader(k: string, v: string) { this.headers[k.toLowerCase()] = v; }
    status = 0; responseText = "";
    onload: null | (() => void) = null; onerror: null | (() => void) = null; onabort: null | (() => void) = null;
    open() {}
    abort() { this.onabort?.(); }
    send(fd: FormData) {
      const file = fd.get("file") as File;
      pending.push({ name: file.name, headers: this.headers, done: (r) => { this.status = 200; this.responseText = JSON.stringify(r); this.onload?.(); }, fail: () => this.onerror?.() });
    }
  }
  const real = globalThis.XMLHttpRequest;
  globalThis.XMLHttpRequest = FakeXhr as unknown as typeof XMLHttpRequest;
  return { pending, restore: () => { globalThis.XMLHttpRequest = real; } };
}

test("a file added is uploaded first; Send waits for it, then sends it", async () => {
  const up = fakeUploads();
  try {
    const c = compose({ plain: true, to: "anna@example.com", subject: "Photo" });
    const picker = document.querySelector<HTMLInputElement>("input[type=file]")!;
    fireEvent.change(picker, { target: { files: [new File(["x".repeat(3000)], "photo.jpg", { type: "image/jpeg" })] } });
    await waitFor(() => assert.equal(up.pending.length, 1));
    assert.equal(up.pending[0]!.name, "photo.jpg");
    assert.equal(up.pending[0]!.headers["x-brevduva-app"], "1", "the app's header, which the desktop app wants on uploads");
    assert.ok(sendButton().disabled, "not while uploading");
    assert.equal(sendButton().textContent, "Uploading…");
    await act(async () => up.pending[0]!.done({ id: "up7", filename: "photo.jpg", contentType: "image/jpeg", size: 3000 }));
    await waitFor(() => assert.ok(!sendButton().disabled));
    fireEvent.click(sendButton());
    await waitFor(() => assert.equal(c.sends().length, 1));
    assert.deepEqual(c.sends()[0]!.body.attachments, [{ uploadId: "up7", filename: "photo.jpg" }]);
  } finally { up.restore(); }
});

test("a failed upload is marked, and doesn't hold up sending", async () => {
  const up = fakeUploads();
  try {
    compose({ plain: true, to: "anna@example.com", subject: "Photo" });
    fireEvent.change(document.querySelector<HTMLInputElement>("input[type=file]")!, { target: { files: [new File(["x"], "big.mov")] } });
    await waitFor(() => assert.equal(up.pending.length, 1));
    await act(async () => up.pending[0]!.fail());
    assert.equal(document.querySelector(".att.err .hint")!.textContent, "failed");
    assert.equal(document.querySelector(".att.err")!.getAttribute("title"), "Upload failed: network error");
    assert.ok(!sendButton().disabled);
  } finally { up.restore(); }
});

test("sending from another address of the account: its identity, and its signature in place of the old one", async () => {
  const c = compose({ plain: true, to: "anna@example.com", subject: "Offer" });
  fireEvent.change(screen.getByRole("combobox", { name: "From" }), { target: { value: "id2" } });
  await waitFor(() => assert.match(plainBody().value, /-- \nSales team/));
  fireEvent.click(sendButton());
  await waitFor(() => assert.equal(c.sends().length, 1));
  assert.equal(c.sends()[0]!.body.identityId, "id2");
});

test("a message the server refuses stays open with the reason, and is saved as a draft", async () => {
  const c = compose({ plain: true, to: "anna@example.com", subject: "Hi" }, {
    "POST /accounts/acc1/send": { status: 502, error: "The mail server is not answering" },
    "POST /accounts/acc1/drafts": { uid: 77 },
  });
  typeBody("Hello");
  fireEvent.click(sendButton());
  await screen.findByText("The mail server is not answering");
  await waitFor(() => assert.ok(writes(c.calls).some((x) => x.path === "/accounts/acc1/drafts")));
  const draft = writes(c.calls).find((x) => x.path === "/accounts/acc1/drafts")!.body;
  assert.deepEqual([draft.to, draft.subject, draft.text], [["anna@example.com"], "Hi", "Hello"]);
  assert.equal(c.closed(), 0);
  assert.deepEqual(c.sent, []);
});

test("a forward of an encrypted message: its first draft is encrypted, and without the recipient's key it is not sent", async () => {
  const m = { id: "m1", subject: "Plan", fromName: "Bo", fromAddr: "bo@example.com", date: "2026-03-02T09:30:00Z", html: null, text: "Secret", to: [], cc: [], replyTo: [], references: [],
    security: { encryption: { status: "decrypted", protocol: "pgp", message: "" } } } as any;
  const none = { pgp: false, smime: false };
  const c = compose({ ...forwardInit(m, ACCOUNTS, "acc1"), plain: true }, {
    "/accounts/acc1/security": { from: "me@example.com", sign: { pgp: true, smime: false }, recipients: [{ email: "anna@example.com", ...none }] },
    "POST /accounts/acc1/drafts": { uid: 5 },
  });
  addTo("anna@example.com");
  await screen.findByText(/No PGP key for anna@example\.com/);
  assert.ok(sendButton().disabled);
  await waitFor(() => assert.ok(writes(c.calls).some((x) => x.path === "/accounts/acc1/drafts")), { timeout: 8000 });
  for (const x of writes(c.calls).filter((x) => x.path === "/accounts/acc1/drafts")) assert.deepEqual(x.body.security, { encrypt: true, protocol: "pgp" });
  assert.deepEqual(c.sends(), []);
});
