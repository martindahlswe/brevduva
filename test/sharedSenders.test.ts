// Sending as a shared mailbox (ui/src/replies.ts, ui/src/sentCopy.ts): a reply to mail in a shared mailbox is sent
// from its address, the "Save sent copies in" menu offers the folders that can take a copy, and the note when a copy
// went to your own Sent says where it is and why.
import { test } from "node:test";
import assert from "node:assert/strict";
import { identityOfFolder, senderFor } from "../ui/src/replies.ts";
import { sentCopyNote, sentFolderChoices } from "../ui/src/sentCopy.ts";
import { setLangOverride } from "../ui/src/i18n.ts";

(globalThis as any).localStorage ??= { getItem: () => null, setItem: () => {}, removeItem: () => {} };

const me = { id: "i1", email: "me@example.test", isDefault: true };
const support = { id: "i2", email: "support@example.test", isDefault: false, sentFolder: "Shared/support/Sent" };
const account = { id: "a", identities: [me, support] } as any;
const msg = (over: object) => ({ fromAddr: "customer@example.org", to: [], cc: [], deliveredTo: [], ...over }) as any;
const inbox = { path: "Shared/support/INBOX", delimiter: "/", namespace: "other" };

test("a reply to mail in a shared mailbox goes from its address", () => {
  // addressed to it: picked by the address, wherever the message is
  assert.equal(senderFor(msg({ to: [{ address: "Support@Example.test" }] }), [account], "a").identity?.id, "i2");
  // addressed to a list (no address of yours on it): picked by the mailbox it is in
  assert.equal(senderFor(msg({ to: [{ address: "help-list@example.org" }] }), [account], "a", inbox).identity?.id, "i2");
  // in a folder deeper inside that mailbox too
  assert.equal(senderFor(msg({}), [account], "a", { ...inbox, path: "Shared/support/Done/2026" }).identity?.id, "i2");
  // addressed to you: your address wins over the mailbox
  assert.equal(senderFor(msg({ cc: [{ address: "me@example.test" }] }), [account], "a", inbox).identity?.id, "i1");
  // in your own folders, or another shared mailbox, or without a folder: the default
  assert.equal(senderFor(msg({}), [account], "a", { path: "INBOX", delimiter: "/", namespace: "personal" }).identity?.id, "i1");
  assert.equal(senderFor(msg({}), [account], "a", { path: "Shared/supporters/INBOX", delimiter: "/", namespace: "other" }).identity?.id, "i1");
  assert.equal(senderFor(msg({}), [account], "a").identity?.id, "i1");
});

test("only a sent folder inside a shared mailbox ties an address to it", () => {
  const own = { id: "x", sentFolder: "Archive/Sent" };
  assert.equal(identityOfFolder([own], { path: "Archive/Sent/2026", delimiter: "/", namespace: "personal" }), undefined);
  assert.equal(identityOfFolder([{ id: "y", sentFolder: "Sent" }], inbox), undefined);
  assert.equal(identityOfFolder([support], { ...inbox, delimiter: null }), undefined);
  assert.equal(identityOfFolder([{ id: "p", sentFolder: "Public.sales.Sent" }], { path: "Public.sales", delimiter: ".", namespace: "shared" })?.id, "p");
});

test("the sent folder menu: your own Sent, then folders that may take a copy", () => {
  const f = (path: string, over: object = {}) => ({ path, delimiter: "/", specialUse: null, selectable: true, namespace: "personal", rights: null, ...over });
  const folders = [
    f("INBOX", { specialUse: "\\Inbox" }), f("Sent", { specialUse: "\\Sent" }), f("Trash", { specialUse: "\\Trash" }),
    f("Projects"), f("Holder", { selectable: false }),
    f("Shared/support/Sent", { namespace: "other", rights: "lrswi" }),
    f("Shared/sales/Sent", { namespace: "other", rights: "lrs" }),
  ];
  assert.deepEqual(sentFolderChoices(folders).map((o) => o.value), ["", "Projects", "Shared/support/Sent"]);
  // what is set stays in the menu, marked, when it can't be used now
  const set = sentFolderChoices(folders, "Shared/sales/Sent");
  assert.equal(set.at(-1)!.value, "Shared/sales/Sent");
  assert.match(set.at(-1)!.label, /can't be used now/);
});

test("the note says where the copy is and why", () => {
  const e = { type: "sentCopy" as const, accountId: "a", folder: "Shared/sales/Sent", reason: "rights", saved: true };
  assert.equal(sentCopyNote(e).message, "Sent. The copy is in your own Sent folder, not in Shared/sales/Sent: you may not add mail to that folder.");
  assert.equal(sentCopyNote({ ...e, reason: "missing", saved: false }).message, "Sent, but no copy was saved: that folder isn't on the server (Shared/sales/Sent).");
  setLangOverride("sv");
  try {
    assert.equal(sentCopyNote({ ...e, reason: "failed" }).message, "Skickat. Kopian ligger i din egen Skickat-mapp, inte i Shared/sales/Sent: servern tog inte emot den.");
  } finally { setLangOverride(null); }
});

test("a message that went but whose copy couldn't be saved says so, and where the draft is", () => {
  const e = { type: "sentCopy" as const, accountId: "a", folder: "Sent", reason: "failed", saved: false, error: "The mail server closed the connection." };
  assert.equal(sentCopyNote(e).message, "Sent, but the copy could not be saved in Sent. The mail server closed the connection.");
  assert.equal(sentCopyNote({ ...e, draftKept: true }).message, "Sent, but the copy could not be saved in Sent. The mail server closed the connection. Your draft stays in Drafts as a copy.");
  setLangOverride("sv");
  try {
    assert.equal(sentCopyNote({ ...e, draftKept: true }).message, "Skickat, men kopian kunde inte sparas i Sent. E-postservern stängde anslutningen. Ditt utkast ligger kvar i Utkast som kopia.");
  } finally { setLangOverride(null); }
});
