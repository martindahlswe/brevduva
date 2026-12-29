// The reading pane (ui/src/Reader.tsx): a message as it is shown, and what its buttons ask of the server or of the
// list around it (moving and deleting go through the list's `act`, writing through `onCompose`).
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import type { AccountSummary } from "../../shared/src/index.ts";
import { Reader } from "../../src/Reader.tsx";
import type { BulkAction, Folder, MessageFull, MessageItem } from "../../src/api.ts";
import type { ComposeInit } from "../../src/Compose.tsx";
import { absent, mockApi, settle, show, writes, type Routes } from "./helpers.tsx";

const folder = (id: string, path: string, specialUse: string | null = null): Folder => ({
  id, accountId: "acc1", path, delimiter: "/", name: path, specialUse, selectable: true, total: 1, unseen: 0, syncing: false, syncError: null,
});
const INBOX = folder("inbox", "INBOX", "\\Inbox"), ARCHIVE = folder("archive", "Archive", "\\Archive"), JUNK = folder("junk", "Junk", "\\Junk"),
  TRASH = folder("trash", "Trash", "\\Trash"), DRAFTS = folder("drafts", "Drafts", "\\Drafts"), PROJECTS = folder("projects", "Projects");
const FOLDERS = [INBOX, ARCHIVE, JUNK, TRASH, DRAFTS, PROJECTS];
const ACCOUNTS: AccountSummary[] = [{
  id: "acc1", name: "Work", email: "me@example.com", indexBodies: false, supportsAcl: false, createdAt: "2026-01-01T00:00:00Z",
  imap: { host: "imap.example.com", port: 993, security: "tls", username: "me" }, smtp: { host: "smtp.example.com", port: 465, security: "tls", username: "me" },
  identities: [{ id: "id1", accountId: "acc1", name: "Me", email: "me@example.com", isDefault: true, signatureHtml: "", signatureText: "", signatureIsHtml: false, replyTo: "" }],
}];

let seq = 0;
/** A message with its own id (the pane keeps what it loaded by id, for the whole test file). */
function message(more: Partial<MessageFull> = {}): MessageFull {
  const id = `m${++seq}`;
  return {
    id, uid: String(seq), subject: "Quarterly numbers", fromName: "Anna Berg", fromAddr: "anna@example.com", date: "2026-03-02T09:30:00Z",
    seen: true, flagged: false, answered: false, hasAttachments: true, folderId: "inbox",
    to: [{ name: "Me", address: "me@example.com" }], cc: [{ name: "Bo", address: "bo@example.com" }], replyTo: [], messageId: `<${id}@example.com>`, references: ["<earlier@example.com>"],
    html: null, text: "Here are the numbers.\nAnna", hasRemoteImages: false,
    attachments: [{ idx: 2, filename: "q1.xlsx", contentType: "application/vnd.ms-excel", size: 20480 }],
    ...more,
  };
}

interface Seen { acts: { action: BulkAction; ids: string[]; target?: string; extra?: Record<string, unknown> }[]; composed: ComposeInit[]; removed: string[]; changed: [string, object][]; unseen: [string, number][] }
function open(m: MessageFull, where: Folder = INBOX, routes: Routes = {}) {
  const calls = mockApi({ [`/messages/${m.id}`]: m, "/prefs": {}, ...routes });
  const seen: Seen = { acts: [], composed: [], removed: [], changed: [], unseen: [] };
  const item: MessageItem = { ...m };
  show(<Reader selection={{ messageId: m.id, threadId: null, item }} folder={where} folders={FOLDERS} accounts={ACCOUNTS} onEmpty={() => {}} onBack={() => {}}
    onChanged={(id, p) => seen.changed.push([id, p])} onUnseen={(f, d) => seen.unseen.push([f, d])} onRemoved={(id) => seen.removed.push(id)}
    onCompose={(i) => seen.composed.push(i)}
    act={async (action, ids, target, extra) => { seen.acts.push({ action, ids, target: target?.id, ...(extra ? { extra } : {}) }); }} />);
  return { calls, seen };
}
const loaded = async () => { await screen.findByRole("toolbar", { name: "Message actions" }); await settle(); };
const button = (name: string) => within(screen.getByRole("toolbar", { name: "Message actions" })).getByRole("button", { name });

test("a message shows its subject, sender, recipients, text and attachments", async () => {
  const m = message();
  open(m);
  await loaded();
  assert.ok(screen.getByRole("heading", { name: "Quarterly numbers" }));
  assert.ok(screen.getByText("Anna Berg"));
  assert.ok(screen.getByText("<anna@example.com>"));
  assert.match(document.querySelector(".reader-head div.sender-meta")!.textContent!, /to Me · cc 1/);
  // the text, in a sandboxed frame without scripts
  const frame = screen.getByTitle("Message") as HTMLIFrameElement;
  assert.match(frame.getAttribute("srcdoc")!, /Here are the numbers\.\nAnna/);
  assert.equal(frame.getAttribute("sandbox"), "allow-same-origin allow-popups allow-popups-to-escape-sandbox");
  const att = screen.getByRole("link", { name: /q1\.xlsx/ });
  assert.equal(att.getAttribute("href"), `/api/messages/${m.id}/attachments/2`);
  assert.match(att.textContent!, /20 KB/);
});

test("Details shows everyone it went to", async () => {
  open(message({ to: [{ name: "Me", address: "me@example.com" }, { name: "", address: "cy@example.com" }, { name: "Di", address: "di@example.com" }] }));
  await loaded();
  assert.match(document.querySelector(".reader-head div.sender-meta")!.textContent!, /to Me, cy@example.com \+1/);
  fireEvent.click(screen.getByRole("button", { name: "Details" }));
  assert.match(document.querySelector(".reader-details")!.textContent!, /To: Me <me@example.com>, cy@example.com, Di <di@example.com>/);
});

test("an unread message is marked as read when it opens", async () => {
  const m = message({ seen: false });
  const { calls, seen } = open(m);
  await waitFor(() => assert.deepEqual(seen.changed, [[m.id, { seen: true }]]));
  assert.deepEqual(writes(calls), [{ method: "PATCH", path: `/messages/${m.id}`, body: { seen: true } }]);
  assert.deepEqual(seen.unseen, [["inbox", -1]]);
});

test("in a shared folder that doesn't allow it, opening does not mark it as read", async () => {
  const m = message({ seen: false });
  const { calls } = open(m, { ...PROJECTS, rights: "lr" });
  await loaded();
  assert.deepEqual(writes(calls), []);
});

test("Reply writes to the sender, quoting the message and keeping the conversation together", async () => {
  const m = message();
  const { seen } = open(m);
  await loaded();
  fireEvent.click(button("Reply"));
  const r = seen.composed[0]!;
  assert.equal(r.to, "anna@example.com");
  assert.equal(r.cc, "");
  assert.equal(r.subject, "Re: Quarterly numbers");
  assert.equal(r.identityId, "id1");
  assert.equal(r.inReplyTo, m.messageId);
  assert.deepEqual(r.references, ["<earlier@example.com>", m.messageId]);
  assert.match(r.html!, /^<p><\/p><p>On .*, Anna Berg wrote:<\/p><blockquote>.*Here are the numbers\..*<\/blockquote>$/s);
});

test("Reply all adds the others it went to, but not yourself", async () => {
  const { seen } = open(message());
  await loaded();
  fireEvent.click(button("Reply all"));
  assert.equal(seen.composed[0]!.to, "anna@example.com");
  assert.equal(seen.composed[0]!.cc, "bo@example.com");
});

test("Forward starts a message with the original below a forwarded-message line", async () => {
  const { seen } = open(message());
  await loaded();
  fireEvent.click(button("Forward"));
  const f = seen.composed[0]!;
  assert.equal(f.subject, "Fwd: Quarterly numbers");
  assert.equal(f.to, undefined);
  assert.match(f.html!, /---------- Forwarded message ----------<br>From: Anna Berg &lt;anna@example.com&gt;<br>.*Subject: Quarterly numbers/);
});

test("Archive and Delete hand the message to the list, which removes it", async () => {
  const m = message();
  const { seen } = open(m);
  await loaded();
  fireEvent.click(button("Archive"));
  await waitFor(() => assert.deepEqual(seen.removed, [m.id]));
  fireEvent.click(button("Delete"));
  await waitFor(() => assert.deepEqual(seen.removed, [m.id, m.id]));
  assert.deepEqual(seen.acts, [{ action: "move", ids: [m.id], target: "archive" }, { action: "delete", ids: [m.id], target: undefined }]);
});

test("Report spam, and Move to another folder", async () => {
  const m = message();
  const { seen } = open(m);
  await loaded();
  fireEvent.click(button("Report spam"));
  fireEvent.click(button("Move to"));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Projects" }));
  await waitFor(() => assert.equal(seen.acts.length, 2));
  assert.deepEqual(seen.acts, [{ action: "spam", ids: [m.id], target: undefined }, { action: "move", ids: [m.id], target: "projects" }]);
});

test("in Trash, deleting asks first, as it is for good", async () => {
  const m = message();
  const { seen } = open(m, TRASH);
  await loaded();
  fireEvent.click(button("Delete forever…"));
  const dialog = await screen.findByRole("alertdialog");
  assert.deepEqual(seen.acts, []);
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => absent(screen.queryByRole("alertdialog")));
  assert.deepEqual(seen.acts, []);
  fireEvent.click(button("Delete forever…"));
  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Delete forever" }));
  await waitFor(() => assert.deepEqual(seen.acts, [{ action: "delete", ids: [m.id], target: undefined }]));
});

test("Star and Mark as unread change the message on the server", async () => {
  const m = message();
  const { calls, seen } = open(m, INBOX, { [`PATCH /messages/${m.id}`]: undefined });
  await loaded();
  fireEvent.click(button("Star"));
  await screen.findByRole("button", { name: "Remove star" });
  fireEvent.click(button("Mark as unread"));
  await screen.findByRole("button", { name: "Mark as read" });
  assert.deepEqual(writes(calls).map((c) => c.body), [{ flagged: true }, { seen: false }]);
  assert.deepEqual(seen.unseen, [["inbox", 1]]);
});

test("a change the server refuses is taken back, with the reason", async () => {
  const m = message();
  const { seen } = open(m, INBOX, { [`PATCH /messages/${m.id}`]: { status: 500, error: "Mailbox is read-only" } });
  await loaded();
  fireEvent.click(button("Star"));
  await screen.findByText("Could not update the message: Mailbox is read-only");
  assert.ok(button("Star"));
  assert.deepEqual(seen.changed, [[m.id, { flagged: true }], [m.id, { seen: true, flagged: false }]]);
});

test("a draft opens in the composer from Edit draft, with its uid so saving replaces it", async () => {
  const m = message({ folderId: "drafts" });
  const { seen } = open(m, DRAFTS, { [`/messages/${m.id}/draft`]: { accountId: "acc1", identityId: "id1", to: "bo@example.com", cc: "", bcc: "", subject: "Plan",
    text: "Hi", html: "<p>Hi</p>", inReplyTo: null, references: [], attachments: [], uid: 42, security: null, readReceipt: false } });
  await loaded();
  absent(screen.queryByRole("button", { name: "Reply" }), "a draft is not replied to");
  fireEvent.click(screen.getByRole("button", { name: "Edit draft" }));
  await waitFor(() => assert.equal(seen.composed.length, 1));
  assert.deepEqual(seen.composed[0], { accountId: "acc1", identityId: "id1", to: "bo@example.com", cc: "", bcc: "", subject: "Plan", body: "Hi", html: "<p>Hi</p>",
    inReplyTo: undefined, references: [], attachments: [], draftUid: 42, security: undefined, readReceipt: false });
});

test("remote images stay blocked until asked for", async () => {
  open(message({ html: "<p>Hi <img src=\"https://tracker.example/p.gif\"></p>", hasRemoteImages: true }));
  await loaded();
  const csp = () => (screen.getByTitle("Message") as HTMLIFrameElement).getAttribute("srcdoc")!.match(/Content-Security-Policy" content="([^"]*)"/)![1]!;
  assert.match(csp(), /img-src[^;]*data:/);
  assert.doesNotMatch(csp(), /img-src[^;]*https:/);
  fireEvent.click(screen.getByRole("button", { name: "Load images" }));
  assert.match(csp(), /img-src[^;]*https:/);
  absent(screen.queryByRole("button", { name: "Load images" }));
});

test("a read receipt asked for is sent, or declined, once", async () => {
  const m = message({ receiptTo: "anna@example.com" });
  const { calls } = open(m, INBOX, { [`POST /messages/${m.id}/receipt`]: undefined });
  const ask = await screen.findByRole("group", { name: "Read receipt" });
  await settle();
  fireEvent.click(within(ask).getByRole("button", { name: "Send a read receipt" }));
  await screen.findByText("Read receipt sent to anna@example.com");
  await waitFor(() => absent(screen.queryByRole("group", { name: "Read receipt" })));
  assert.deepEqual(writes(calls), [{ method: "POST", path: `/messages/${m.id}/receipt`, body: { send: true } }]);
});

test("a message that can't be loaded says why", async () => {
  const m = message();
  mockApi({ [`/messages/${m.id}`]: { status: 404, error: "Message not found" }, "/prefs": {} });
  show(<Reader selection={{ messageId: m.id, threadId: null, item: m }} folder={INBOX} folders={FOLDERS} accounts={ACCOUNTS} onEmpty={() => {}} onBack={() => {}}
    onChanged={() => {}} onRemoved={() => {}} onCompose={() => {}} act={async () => {}} />);
  await screen.findByText("Message not found");
});

test("a conversation opens its newest message; deleting it removes every message", async () => {
  const a = message({ subject: "Plan", date: "2026-03-01T09:00:00Z" }), b = message({ subject: "Re: Plan", fromName: "Bo", fromAddr: "bo@example.com", date: "2026-03-02T09:00:00Z" });
  const removed: string[] = [], acts: [BulkAction, string[]][] = [];
  let emptied = 0;
  const calls = mockApi({ "/threads/t1": [{ ...a, folderName: "Inbox" }, { ...b, folderName: "Inbox" }], [`/messages/${b.id}`]: b, "/prefs": {} });
  // as in the mail view, an emptied conversation closes the pane
  function Pane() {
    const [shown, setShown] = useState(true);
    return shown ? <Reader selection={{ messageId: b.id, threadId: "t1", item: b }} folder={INBOX} folders={FOLDERS} accounts={ACCOUNTS} onEmpty={() => { emptied++; setShown(false); }} onBack={() => {}}
      onChanged={() => {}} onRemoved={(id) => removed.push(id)} onCompose={() => {}} act={async (action, ids) => { acts.push([action, ids]); }} /> : null;
  }
  show(<Pane />);
  await screen.findByRole("heading", { name: "Plan" });
  assert.match(calls.find((c) => c.path.startsWith("/threads/t1"))!.path, /preview=1/); // the closed rows' first words
  assert.equal(document.querySelector(".thread-names")!.textContent, "Anna Berg and Bo");
  assert.equal(document.querySelector(".thread-count")!.textContent, "2 messages");
  assert.equal(document.querySelector(".thread-people")!.textContent, "2 people");
  absent(screen.queryByText("External"));
  // the older one is a row to open; the newer one is open
  assert.ok(screen.getByRole("button", { name: /^Anna Berg/ }).classList.contains("collapsed"));
  await loaded();
  assert.ok(screen.getByText("<bo@example.com>"));
  fireEvent.click(screen.getByRole("button", { name: "Delete conversation" }));
  await waitFor(() => assert.deepEqual(removed, [a.id, b.id]));
  assert.deepEqual(acts, [["delete", [a.id, b.id]]]);
  assert.equal(emptied, 1);
});

test("a conversation can be shown newest first; the button above it switches the order and remembers it", async () => {
  const a = message({ subject: "Trip", date: "2026-03-01T09:00:00Z" }), b = message({ subject: "Re: Trip", fromName: "Bo", fromAddr: "bo@example.com", date: "2026-03-02T09:00:00Z" });
  localStorage.setItem("ncmail.pref.threadOrder", "newest");
  mockApi({ "/threads/t2": [{ ...a, folderName: "Inbox" }, { ...b, folderName: "Inbox" }], [`/messages/${b.id}`]: b, "/prefs": {} });
  show(<Reader selection={{ messageId: b.id, threadId: "t2", item: b }} folder={INBOX} folders={FOLDERS} accounts={ACCOUNTS} onEmpty={() => {}} onBack={() => {}}
    onChanged={() => {}} onRemoved={() => {}} onCompose={() => {}} act={async () => {}} />);
  await screen.findByRole("heading", { name: "Trip" });
  await loaded();
  const order = () => [...document.querySelectorAll(".thread-list > *")].map((el) => (el.textContent!.includes("Anna Berg") ? "a" : "b"));
  // newest at the top: Bo's reply first, and it is the open one
  assert.deepEqual(order(), ["b", "a"]);
  assert.ok(screen.getByRole("button", { name: /^Anna Berg/ }).classList.contains("collapsed"));
  fireEvent.click(screen.getByRole("button", { name: "Newest first" }));
  assert.equal(screen.getByRole("menuitemcheckbox", { name: "Newest first" }).getAttribute("aria-checked"), "true");
  fireEvent.click(screen.getByRole("menuitemcheckbox", { name: "Oldest first" }));
  await waitFor(() => assert.deepEqual(order(), ["a", "b"]));
  assert.ok(screen.getByRole("button", { name: "Oldest first" }));
  assert.equal(localStorage.getItem("ncmail.pref.threadOrder"), "oldest");
});

test("a conversation's header: the subject without its marks, External beside it, and one button that opens or closes every message", async () => {
  const a = message({ subject: "Contract", date: "2026-03-01T09:00:00Z" }), b = message({ subject: "[External] Re: Contract", fromName: "Bo", fromAddr: "bo@example.com", date: "2026-03-02T09:00:00Z" });
  mockApi({ "/threads/t3": [{ ...a, folderName: "Inbox" }, { ...b, folderName: "Inbox" }], [`/messages/${a.id}`]: a, [`/messages/${b.id}`]: b, "/prefs": {} });
  show(<Reader selection={{ messageId: b.id, threadId: "t3", item: b }} folder={INBOX} folders={FOLDERS} accounts={ACCOUNTS} onEmpty={() => {}} onBack={() => {}}
    onChanged={() => {}} onRemoved={() => {}} onCompose={() => {}} act={async () => {}} />);
  const title = await screen.findByRole("heading", { name: "Contract" });
  assert.equal(title.title, "[External] Re: Contract", "the whole subject on hover");
  screen.getByText("External");
  await loaded();
  assert.equal(document.querySelectorAll(".thread-list .collapsed").length, 1);
  fireEvent.click(screen.getByRole("button", { name: "Expand all" }));
  assert.equal(document.querySelectorAll(".thread-list .collapsed").length, 0);
  fireEvent.click(screen.getByRole("button", { name: "Collapse all" }));
  assert.equal(document.querySelectorAll(".thread-list .collapsed").length, 2);
  screen.getByRole("button", { name: "Expand all" });
});

test("a name or file name that turns text around does not touch the address beside it", async () => {
  open(message({ fromName: "\u202eAnna Berg", fromAddr: "anna\u202e@example.com", to: [{ name: "חנה", address: "hanna@example.com" }],
    attachments: [{ idx: 2, filename: "plan_\u202efdp.exe", contentType: "application/octet-stream", size: 1 }] }));
  await loaded();
  fireEvent.click(screen.getByRole("button", { name: "Details" }));
  assert.ok(!/[\u202a-\u202e]/.test(document.querySelector(".thread-card")!.textContent!));
  assert.equal(screen.getByText("<anna@example.com>", { selector: ".sender-main > div:first-child bdi" }).getAttribute("dir"), "ltr");
  // names and addresses each stand in an element that keeps their direction to themselves
  assert.equal(screen.getByText("חנה", { selector: ".reader-details bdi" }).textContent, "חנה");
  assert.equal(screen.getByText("<hanna@example.com>", { selector: ".reader-details bdi" }).getAttribute("dir"), "ltr");
  assert.equal(screen.getByText("plan_fdp.exe").tagName, "BDI");
});

const LINKS = '<p><a href="https://login.other.test/a">www.example.com</a> <a href="https://login.other.test/b" target="_blank">www.example.com</a> <a href="https://www.example.com/">www.example.com</a></p>';
const shownLinks = () => [...new DOMParser().parseFromString((screen.getByTitle("Message") as HTMLIFrameElement).getAttribute("srcdoc")!, "text/html").querySelectorAll("a")];

test("a link that lies has no address in the message; the banner opens it, after a question", async () => {
  const opened: string[] = [];
  const real = window.open;
  window.open = ((url: string) => { opened.push(url); return null; }) as typeof window.open;
  try {
    open(message({ html: LINKS }));
    await loaded();
    const links = shownLinks();
    assert.deepEqual(links.map((a) => a.getAttribute("href")), [null, null, "https://www.example.com/"]);
    assert.deepEqual(links.map((a) => a.getAttribute("data-ncmail-link")), ["1", "2", null]);
    fireEvent.click(screen.getByRole("button", { name: "Open link 2…" }));
    let ask = await screen.findByRole("alertdialog", { name: "Open this link?" });
    assert.match(ask.textContent!, /The link says example\.com but goes to login\.other\.test\./);
    fireEvent.click(within(ask).getByRole("button", { name: "Cancel" }));
    await waitFor(() => absent(screen.queryByRole("alertdialog", { name: "Open this link?" })));
    assert.deepEqual(opened, []);
    fireEvent.click(screen.getByRole("button", { name: "Open link 2…" }));
    ask = await screen.findByRole("alertdialog", { name: "Open this link?" });
    fireEvent.click(within(ask).getByRole("button", { name: "Open anyway" }));
    await waitFor(() => assert.deepEqual(opened, ["https://login.other.test/b"]));
  } finally { window.open = real; }
});

test("with the warning dismissed its links still do not open, and it can be shown again", async () => {
  open(message({ html: LINKS }));
  await loaded();
  fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
  absent(screen.queryByRole("button", { name: "Open link 1…" }));
  assert.equal(shownLinks()[0]!.getAttribute("href"), null);
  screen.getByText(/do not open from the message/);
  fireEvent.click(screen.getByRole("button", { name: "Show the warning" }));
  screen.getByRole("button", { name: "Open link 1…" });
});

test("every link that lies can be opened from the banner, however many there are", async () => {
  open(message({ html: Array.from({ length: 8 }, (_, i) => `<a href="https://login.other.test/${i}">www.example.com</a>`).join(" ") }));
  await loaded();
  assert.equal(screen.getAllByRole("button", { name: /^Open link/ }).length, 6);
  fireEvent.click(screen.getByRole("button", { name: "Show all 8 links" }));
  assert.equal(screen.getAllByRole("button", { name: /^Open link/ }).length, 8);
});

test("Forward and Forward as attachment of an encrypted message start out encrypted", async () => {
  const { seen } = open(message({ security: { encryption: { status: "decrypted", protocol: "pgp" } } } as any));
  await loaded();
  fireEvent.click(button("Forward"));
  fireEvent.click(button("More"));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Forward as attachment" }));
  assert.deepEqual(seen.composed.map((c) => c.security), Array(2).fill({ sign: false, encrypt: true, protocol: "pgp" }));
});

test("a closed message in a conversation shows its first words", async () => {
  const a = message({ subject: "Lunch", fromName: "Anna Berg", preview: "Shall we say noon?" }), b = message({ subject: "Re: Lunch", fromName: "Bo", fromAddr: "bo@example.com" });
  mockApi({ "/threads/t9": [{ ...a, folderName: "Inbox" }, { ...b, folderName: "Inbox" }], [`/messages/${b.id}`]: b, "/prefs": {} });
  show(<Reader selection={{ messageId: b.id, threadId: "t9", item: b }} folder={INBOX} folders={FOLDERS} accounts={ACCOUNTS} onEmpty={() => {}} onBack={() => {}}
    onChanged={() => {}} onRemoved={() => {}} onCompose={() => {}} act={async () => {}} />);
  await loaded();
  const card = document.querySelector(".thread-card.collapsed")!;
  assert.equal(card.querySelector(".msg-from")!.textContent, "Anna Berg");
  assert.equal(card.querySelector(".collapsed-text")!.textContent, "Shall we say noon?");
});

const INVITE = { method: "REQUEST", summary: "Planning", start: "2026-12-31T12:00:00Z", end: "2026-12-31T13:00:00Z", startAt: Date.UTC(2026, 11, 31, 12), endAt: Date.UTC(2026, 11, 31, 13), allDay: false,
  location: "Room 4", status: "CONFIRMED", organizer: { email: "anna@example.com", name: "Anna Berg" }, attendees: 2, linked: true, calendarName: "Home", imported: "tentative", answer: "", calendarAppUrl: null, inApp: true,
  invited: [{ email: "anna@example.com", name: "Anna Berg", answer: "accepted", organizer: true }, { email: "bo@example.com", name: "", answer: "", organizer: false }] };

test("an invitation: its title, when, where and who, where it stands, and the answers", async () => {
  const m = message({ hasInvite: true });
  const { calls } = open(m, INBOX, { [`/messages/${m.id}/invite`]: INVITE, [`/messages/${m.id}/invite/answer`]: {} });
  const card = await screen.findByRole("group", { name: "Invitation" });
  assert.equal(card.querySelector("b")!.textContent, "Planning");
  // the organizer sent it, so is not named again
  assert.match(card.textContent!, /Room 4 · 2 people/);
  assert.match(card.textContent!, /In your calendar Home, not answered yet\./);
  fireEvent.click(within(card).getByRole("button", { name: "2 people" }));
  assert.match(card.querySelector(".invite-people")!.textContent!, /Anna Berg \(organizer\)bo@example\.com/);
  fireEvent.click(within(card).getByRole("button", { name: "Going" }));
  await waitFor(() => assert.deepEqual(writes(calls).map((c) => [c.path, c.body]), [[`/messages/${m.id}/invite/answer`, { answer: "accepted" }]]));
});

test("an invitation passed on by someone else says who it is from", async () => {
  const m = message({ hasInvite: true });
  open(m, INBOX, { [`/messages/${m.id}/invite`]: { ...INVITE, organizer: { email: "cy@example.com", name: "Cy" }, status: "CANCELLED" } });
  const card = await screen.findByRole("group", { name: "Invitation" });
  assert.equal(card.querySelector("b")!.textContent, "Cancelled: Planning");
  assert.match(card.textContent!, /from Cy/);
  absent(within(card).queryByRole("button", { name: "Going" }));
});
