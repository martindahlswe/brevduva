// Moving a folder by dragging it onto another one, or from its "Move folder to" menu (ui/src/folderDrag.ts): which
// moves are offered, and that only this window's own drag moves anything.
import { test } from "node:test";
import assert from "node:assert/strict";
import { FOLDER, droppedFolder, endFolderDrag, moveTargets, parentPath, startFolderDrag, whyNotMovable, whyNotMoveTo, type MovableFolder } from "../ui/src/folderDrag.ts";

let n = 0;
const f = (path: string, more: Partial<MovableFolder> = {}): MovableFolder =>
  ({ id: String(++n), accountId: "a1", path, name: path.split("/").pop()!, delimiter: "/", specialUse: null, namespace: "personal", rights: null, ...more });

const inbox = f("INBOX", { specialUse: "\\Inbox", name: "INBOX" });
const sent = f("Sent", { specialUse: "\\Sent" });
const trash = f("Trash", { specialUse: "\\Trash" });
const work = f("Work");
const acme = f("Work/Acme");
const deep = f("Work/Acme/2026");
const projects = f("Projekt med å ä ö");
const holder = f("Holder");
const allMail = f("Holder/All Mail", { specialUse: "\\All" });
const shared = f("Shared/bo/Team", { namespace: "other", rights: "lrswipkxtea" });
const sharedRo = f("Shared/bo/Read", { namespace: "other", rights: "lr" });
const other = f("Elsewhere", { accountId: "a2" });
const all = [inbox, sent, trash, work, acme, deep, projects, holder, allMail, shared, sharedRo, other];

test("Inbox, the special folders and a folder holding one stay where they are", () => {
  assert.equal(whyNotMovable(inbox, all), "special");
  assert.equal(whyNotMovable(sent, all), "special");
  assert.equal(whyNotMovable(trash, all), "special");
  assert.equal(whyNotMovable(holder, all), "special-inside");
  assert.equal(whyNotMovable(work, all), null);
  assert.equal(whyNotMovable(projects, all), null);
  assert.equal(whyNotMovable(sharedRo, all), "rights");
  assert.equal(whyNotMovable(shared, all), null);
});

test("a folder cannot go into itself or one of its own subfolders", () => {
  assert.equal(whyNotMoveTo(work, work, all), "itself");
  assert.equal(whyNotMoveTo(work, acme, all), "itself");
  assert.equal(whyNotMoveTo(work, deep, all), "itself");
  // a sibling whose name only starts the same is not inside it
  const workshop = f("Workshop");
  assert.equal(whyNotMoveTo(work, workshop, [...all, workshop]), null);
});

test("into another folder, to the top, and nothing where it already is", () => {
  assert.equal(whyNotMoveTo(projects, work, all), null);
  assert.equal(whyNotMoveTo(projects, acme, all), null);
  assert.equal(whyNotMoveTo(acme, work, all), "same");
  assert.equal(whyNotMoveTo(acme, null, all), null);
  assert.equal(whyNotMoveTo(work, null, all), "same");
  assert.equal(parentPath(deep), "Work/Acme");
  assert.equal(parentPath(work), null);
});

test("folders go into Inbox and Archive, but not into Drafts, Sent, Junk or Trash", () => {
  const archive = f("Archive", { specialUse: "\\Archive" });
  const junk = f("Junk", { specialUse: "\\Junk" });
  const drafts = f("Drafts", { specialUse: "\\Drafts" });
  const list = [...all, archive, junk, drafts];
  assert.equal(whyNotMoveTo(projects, inbox, list), null);
  assert.equal(whyNotMoveTo(projects, archive, list), null);
  for (const x of [sent, trash, junk, drafts]) assert.equal(whyNotMoveTo(projects, x, list), "special-target");
  // a folder already in Trash may come back out of it
  const binned = f("Trash/Old");
  assert.equal(whyNotMoveTo(binned, null, [...list, binned]), null);
});

test("a name already used there, in any case, is refused", () => {
  const top = f("acme");
  assert.equal(whyNotMoveTo(acme, null, [...all, top]), "taken");
  const twin = f("Projects/Acme");
  const p = f("Projects");
  assert.equal(whyNotMoveTo(acme, p, [...all, p, twin]), "taken");
});

test("other accounts, shared folders and folders without the right to add subfolders", () => {
  assert.equal(whyNotMoveTo(work, other, all), "account");
  assert.equal(whyNotMoveTo(work, shared, all), "shared");
  assert.equal(whyNotMoveTo(shared, null, all), "shared");
  const sharedNoK = f("Shared/bo/Other", { namespace: "other", rights: "lrswiptea" });
  const sharedMovable = f("Shared/bo/Mine", { namespace: "other", rights: "lrswipkxtea" });
  assert.equal(whyNotMoveTo(sharedMovable, sharedNoK, [...all, sharedNoK, sharedMovable]), "rights");
  assert.equal(whyNotMoveTo(sharedMovable, shared, [...all, sharedMovable]), null);
});

test("the menu offers only the folders it may go into", () => {
  const ids = moveTargets(projects, all.filter((x) => x.accountId === "a1")).map((x) => x.path);
  assert.ok(ids.includes("Work") && ids.includes("Work/Acme") && ids.includes("INBOX"));
  assert.ok(!ids.includes("Sent") && !ids.includes("Trash"));
  assert.ok(!ids.includes("Projekt med å ä ö"));
  assert.ok(!ids.includes("Shared/bo/Team"));
  const forWork = moveTargets(work, all).map((x) => x.path);
  assert.ok(!forWork.includes("Work/Acme") && !forWork.includes("Work/Acme/2026") && !forWork.includes("Elsewhere"));
});

test("a drop counts only for this window's own folder drag", () => {
  endFolderDrag();
  assert.equal(droppedFolder((t) => (t === FOLDER ? work.id : "")), null);
  startFolderDrag(work.id);
  assert.equal(droppedFolder((t) => (t === FOLDER ? acme.id : "")), null);
  assert.equal(droppedFolder((t) => (t === FOLDER ? work.id : "")), work.id);
  endFolderDrag();
  assert.equal(droppedFolder((t) => (t === FOLDER ? work.id : "")), null);
});

test("a server that keeps every folder under \"INBOX.\" (Courier, Cyrus): the prefix is the top level", () => {
  const p = (path: string, more: Partial<MovableFolder> = {}): MovableFolder =>
    f(path, { delimiter: ".", name: path.split(".").pop()!, prefix: "INBOX.", accountId: "c1", ...more });
  const pInbox = f("INBOX", { delimiter: ".", specialUse: "\\Inbox", name: "INBOX", accountId: "c1" });
  const pTrash = p("INBOX.Trash", { specialUse: "\\Trash" });
  const pArchive = p("INBOX.Archive", { specialUse: "\\Archive" });
  const pCustomers = p("INBOX.Customers");
  const pAcme = p("INBOX.Customers.Acme");
  const pBeta = p("INBOX.Beta");
  const list = [pInbox, pTrash, pArchive, pCustomers, pAcme, pBeta];
  // a folder right under the prefix is at the top, not inside Inbox
  assert.equal(parentPath(pCustomers), null);
  assert.equal(parentPath(pAcme), "INBOX.Customers");
  assert.equal(whyNotMoveTo(pCustomers, null, list), "same");
  assert.equal(whyNotMoveTo(pAcme, null, list), null);
  assert.equal(whyNotMoveTo(pBeta, pCustomers, list), null);
  assert.equal(whyNotMoveTo(pBeta, pArchive, list), null);
  // a folder put in Inbox would land at the top, so Inbox is not offered as a place of its own
  assert.equal(whyNotMoveTo(pAcme, pInbox, list), "special-target");
  assert.ok(!moveTargets(pAcme, list).some((x) => x.path === "INBOX"));
  // a name already at the top is taken there
  const pAcmeTop = p("INBOX.Acme");
  assert.equal(whyNotMoveTo(pAcme, null, [...list, pAcmeTop]), "taken");
  // a server whose Inbox does hold folders ("INBOX/Work", no prefix) keeps Inbox as a place
  const work2 = f("INBOX/Work", { accountId: "c2" }), inbox2 = f("INBOX", { specialUse: "\\Inbox", name: "INBOX", accountId: "c2" });
  assert.equal(parentPath(work2), "INBOX");
  assert.equal(whyNotMoveTo(f("Other", { accountId: "c2" }), inbox2, [inbox2, work2]), null);
});
