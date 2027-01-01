// The phone layout (ui/src/phone.tsx): what the screens do in a window as narrow as a phone. A message's actions are at
// the bottom, a menu's choices take the menu's place, writing has its tools in the title bar, and Settings shows one thing
// at a time. Every test here runs at 400 points; the other component tests run at a computer's width.
import { before, after, test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import type { AccountSummary } from "../../shared/src/index.ts";
import { Compose } from "../../src/Compose.tsx";
import { useContextMenu } from "../../src/ContextMenu.tsx";
import { PhoneBar, PhoneShellProvider, usePhoneSearch } from "../../src/phone.tsx";
import { Reader } from "../../src/Reader.tsx";
import { Settings, type SettingsPage } from "../../src/Settings.tsx";
import type { Folder, MessageFull } from "../../src/api.ts";
import type { MenuItem } from "../../src/ui.tsx";
import { absent, mockApi, settle, show, writes } from "./helpers.tsx";

const real = window.matchMedia;
before(() => {
  window.matchMedia = ((q: string) => {
    const max = /max-width: (\d+)px/.exec(q), min = /min-width: (\d+)px/.exec(q);
    return { matches: (!!max || !!min) && (!max || 400 <= +max[1]!) && (!min || 400 >= +min[1]!), media: q, addEventListener() {}, removeEventListener() {} };
  }) as unknown as typeof window.matchMedia;
});
after(() => { window.matchMedia = real; });

const ACCOUNT: AccountSummary = {
  id: "acc1", name: "Work", email: "anna@example.com", indexBodies: false, supportsAcl: false, createdAt: "2026-01-01T00:00:00Z",
  imap: { host: "imap.example.com", port: 993, security: "tls", username: "anna@example.com" }, smtp: { host: "smtp.example.com", port: 465, security: "tls", username: "anna@example.com" },
  identities: [{ id: "id1", accountId: "acc1", name: "Anna", email: "anna@example.com", isDefault: true, signatureHtml: "", signatureText: "", signatureIsHtml: false, replyTo: "" }],
};
const folder = (id: string, path: string, specialUse: string | null = null): Folder => ({ id, accountId: "acc1", path, delimiter: "/", name: path, specialUse, selectable: true, total: 1, unseen: 0, syncing: false, syncError: null });
const INBOX = folder("inbox", "INBOX", "\\Inbox"), FOLDERS = [INBOX, folder("archive", "Archive", "\\Archive"), folder("trash", "Trash", "\\Trash"), folder("projects", "Projects")];
const click = (name: string | RegExp, role = "button") => fireEvent.click(screen.getByRole(role, { name }));

/** What the open menu offers. */
const menuLabels = async () => { await screen.findByRole("menu"); return [...document.querySelectorAll(".ctx .menu-label")].map((e) => e.textContent!); };

// ---------------------------------------------------------------- the title bar

function Shell({ onBack, menu }: { onBack?: () => void; menu?: MenuItem[] }) {
  const [bar, setBar] = useState<HTMLElement | null>(null), [searching, setSearching] = useState(false), [q, setQ] = useState("lunch");
  const View = () => { usePhoneSearch(() => setQ("")); return <PhoneBar title="Inbox" note="offline" search onBack={onBack} menu={menu} />; };
  const [view] = useState(() => View);
  const V = view;
  return <PhoneShellProvider value={{ bar, searching, setSearching }}>
    <header ref={setBar} />{searching && <button onClick={() => setSearching(false)}>Close search</button>}<output>{q}</output><V />
  </PhoneShellProvider>;
}

test("a view's title, back and icons are in the title bar", () => {
  let backs = 0;
  show(<Shell onBack={() => backs++} menu={[{ label: "Refresh" }]} />);
  const bar = within(document.querySelector("header")!);
  assert.equal(bar.getByRole("heading", { level: 1 }).textContent, "Inbox · offline");
  fireEvent.click(bar.getByRole("button", { name: "Back" }));
  assert.equal(backs, 1);
  assert.ok(bar.getByRole("button", { name: "More" }));
});

test("a search closed is a search cleared: nothing hidden goes on filtering the list", () => {
  show(<Shell />);
  assert.equal(document.querySelector("output")!.textContent, "lunch"); // (not by opening the view)
  click("Search");
  assert.equal(document.querySelector("output")!.textContent, "lunch");
  click("Close search");
  assert.equal(document.querySelector("output")!.textContent, "");
});

// ---------------------------------------------------------------- menus

test("a choice with choices of its own shows them in the menu's place", async () => {
  const chosen: string[] = [];
  const items: MenuItem[] = [{ label: "Refresh", onClick: () => chosen.push("refresh") }, { label: "Sort by", children: [{ label: "Order", heading: true }, { label: "Newest", onClick: () => chosen.push("newest") }] }];
  const Opener = () => { const menu = useContextMenu(); return <button onClick={(e) => menu(e, items)}>open</button>; };
  show(<Opener />);
  click("open");
  fireEvent.click(await screen.findByRole("menuitem", { name: "Sort by" }));
  const newest = await screen.findByRole("menuitem", { name: "Newest" });
  absent(screen.queryByRole("menuitem", { name: "Refresh" }));
  // a heading says what follows; it is nothing to choose
  absent(screen.queryByRole("menuitem", { name: "Order" }));
  assert.ok(screen.getByText("Order"));
  fireEvent.click(newest);
  assert.deepEqual(chosen, ["newest"]);
  absent(screen.queryByRole("menu"));
});

// ---------------------------------------------------------------- a message

test("an open message has Reply, Reply all, Archive, Delete and More at the bottom, and no toolbar above it", async () => {
  const m: MessageFull = {
    id: "phone1", uid: "1", subject: "Lunch", fromName: "Bo", fromAddr: "bo@example.com", date: "2026-03-02T09:30:00Z", seen: true, flagged: false, answered: false, hasAttachments: false, folderId: "inbox",
    to: [{ name: "Anna", address: "anna@example.com" }], cc: [], replyTo: [], messageId: "<phone1@example.com>", references: [], html: null, text: "Noon?", hasRemoteImages: false, attachments: [],
  };
  mockApi({ "/messages/phone1": m, "/prefs": {} });
  const acts: string[] = [], composed: unknown[] = [];
  show(<Reader selection={{ messageId: m.id, threadId: null, item: { ...m } }} folder={INBOX} folders={FOLDERS} accounts={[ACCOUNT]} onEmpty={() => {}} onBack={() => {}} onChanged={() => {}} onUnseen={() => {}} onRemoved={() => {}}
    onCompose={(i) => composed.push(i)} act={async (action, ids, target) => { acts.push([action, ...ids, target?.id].join(" ")); }} />);
  const row = await screen.findByRole("toolbar", { name: "Message actions" });
  await settle();
  assert.ok(row.classList.contains("phone-acts"));
  absent(document.querySelector(".reader-toolbar"));
  assert.deepEqual(within(row).getAllByRole("button").map((b) => b.textContent), ["Reply", "Reply all", "Archive", "Delete", "More"]);
  fireEvent.click(within(row).getByRole("button", { name: "Reply" }));
  assert.equal(composed.length, 1);
  fireEvent.click(within(row).getByRole("button", { name: "Archive" }));
  await waitFor(() => assert.deepEqual(acts, ["move phone1 archive"]));
  // the rest is under More, a folder to move to included; a phone has no second window to open it in
  fireEvent.click(within(row).getByRole("button", { name: "More" }));
  const offered = await menuLabels();
  for (const name of ["Forward", "Move to", "Copy to", "Labels", "Mark as unread", "Star", "Snooze", "Print"]) assert.ok(offered.includes(name), `${name} in ${offered}`);
  absent(screen.queryByRole("menuitem", { name: "Open in new window" }));
  click("Move to", "menuitem");
  fireEvent.click(await screen.findByRole("menuitem", { name: "Projects" }));
  await waitFor(() => assert.deepEqual(acts, ["move phone1 archive", "move phone1 projects"]));
});

// ---------------------------------------------------------------- writing

test("writing: attach, More and Send are in the title bar, and More has what the bottom row had", async () => {
  const calls = mockApi({ "/templates": [], "POST /accounts/acc1/send": { queued: true, outboxId: "o1" } });
  let closed = 0;
  show(<Compose accounts={[ACCOUNT]} init={{ plain: true, to: "bo@example.com", subject: "Lunch" }} undoSeconds={10} onSent={() => {}} onClose={() => closed++} onChanged={() => {}} />);
  absent(document.querySelector(".modal-foot"));
  const head = within(document.querySelector<HTMLElement>(".modal-head")!);
  for (const name of ["Close", "Attach files", "More", "Send"]) assert.ok(head.getByRole("button", { name }), name);
  fireEvent.click(head.getByRole("button", { name: "More" }));
  const offered = await menuLabels();
  for (const name of ["Templates", "Sign or encrypt this message", "Remind me if no reply", "Save draft", "Delete draft…"]) assert.ok(offered.includes(name), `${name} in ${offered}`);
  fireEvent.click(screen.getByRole("menuitemcheckbox", { name: "Ask for a read receipt" }));
  fireEvent.click(head.getByRole("button", { name: "Send" }));
  await waitFor(() => assert.equal(closed, 1));
  const sent = writes(calls).find((c) => c.path.endsWith("/send"))!.body;
  assert.deepEqual([sent.to, sent.readReceipt], [["bo@example.com"], true]);
});

// ---------------------------------------------------------------- Settings

function ShowSettings({ start = { kind: "reading" }, atList = true, onClose }: { start?: SettingsPage; atList?: boolean; onClose?: () => void }) {
  const [page, setPage] = useState<SettingsPage>(start);
  return <><Settings accounts={[ACCOUNT]} page={page} onPage={setPage} startAtList={atList} onClose={onClose} onChanged={() => {}} onAdded={() => {}} onRemoved={() => {}} />
    <button onClick={() => setPage({ kind: "writing" })}>from elsewhere</button></>;
}
const title = () => document.querySelector(".phone-head h1")?.textContent;
const atList = () => document.querySelector(".settings")!.classList.contains("at-list");

test("Settings: a list, then a page, and back the same way until it closes", async () => {
  mockApi({ "/prefs": {} });
  let closed = 0;
  show(<ShowSettings onClose={() => closed++} />);
  assert.deepEqual([title(), atList()], ["Settings", true]);
  // the page the list was opened over can be chosen too
  click("Reading");
  await waitFor(() => assert.deepEqual([title(), atList()], ["Reading", false]));
  click("Back");
  await waitFor(() => assert.deepEqual([title(), atList()], ["Settings", true]));
  assert.equal(closed, 0);
  click("Back");
  await waitFor(() => assert.equal(closed, 1));
});

test("Settings: an account has a list of its own pages", async () => {
  mockApi({ "/prefs": {}, "/accounts/acc1/identities": ACCOUNT.identities });
  show(<ShowSettings />);
  click(/Work/);
  await waitFor(() => assert.equal(title(), "Work"));
  click("Sender addresses");
  await waitFor(() => assert.deepEqual([title(), atList()], ["Sender addresses", false]));
  click("Back");
  await waitFor(() => assert.deepEqual([title(), atList()], ["Work", true]));
  click("Back");
  await waitFor(() => assert.equal(title(), "Settings"));
});

test("Settings: a page asked for from elsewhere is shown at once, over the list", async () => {
  mockApi({ "/prefs": {} });
  show(<ShowSettings />);
  click("from elsewhere");
  await waitFor(() => assert.deepEqual([title(), atList()], ["Writing", false]));
});

test("Settings opened at a page shows that page, not the list", () => {
  mockApi({ "/prefs": {} });
  show(<ShowSettings start={{ kind: "privacy" }} atList={false} />);
  assert.deepEqual([title(), atList()], ["Privacy", false]);
});
