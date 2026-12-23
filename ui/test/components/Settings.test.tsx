// Settings (ui/src/Settings.tsx and its pages): what shows when the mail service doesn't answer (the app's own pages
// still work; a page of server settings says so once and shows no made-up values), the account page's one form and one
// save bar, an unsaved mail server name asked about before leaving, numbers written one way, and buttons that say what
// they act on.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import type { AccountSummary } from "../../shared/src/index.ts";
import { Settings } from "../../src/Settings.tsx";
import { SettingsWindow } from "../../src/SettingsWindow.tsx";
import { IndexSettings } from "../../src/IndexSettings.tsx";
import type { SettingsPage } from "../../src/Settings.tsx";
import { absent, mockApi, show, writes, type Routes } from "./helpers.tsx";

const ACCOUNT: AccountSummary = {
  id: "acc1", name: "Work", email: "anna@example.com", identities: [], indexBodies: false, supportsAcl: false, createdAt: "2026-01-01T00:00:00Z",
  imap: { host: "imap.example.com", port: 993, security: "tls", username: "anna@example.com" },
  smtp: { host: "smtp.example.com", port: 465, security: "tls", username: "anna@example.com" },
};
const DOWN = { status: 503, error: "The mail service did not answer" };
const type = (el: HTMLElement, value: string) => fireEvent.change(el, { target: { value } });

/** Settings as the app shows it, moving between pages as the app does. */
function ShowSettings({ start }: { start: SettingsPage }) {
  const [page, setPage] = useState<SettingsPage>(start);
  return <Settings accounts={[ACCOUNT]} page={page} onPage={setPage} onChanged={() => {}} onAdded={() => {}} onRemoved={() => {}} />;
}

// ---------------------------------------------------------------- the Settings window

test("the Settings window: while the accounts load, and when they don't, the app's own pages work", async () => {
  let accounts: "slow" | "down" | "up" = "slow";
  let answer: (v: unknown) => void = () => {};
  mockApi({
    "GET /accounts": () => accounts === "slow" ? new Promise((r) => { answer = r; }) : accounts === "down" ? DOWN : [ACCOUNT],
  });
  show(<SettingsWindow initial={{ kind: "reading" }} />);
  // not a blank window: Reading is there at once, and the menu says the accounts are coming
  assert.ok(await screen.findByRole("heading", { name: "Reading", level: 2 }));
  assert.ok(screen.getByText("Loading accounts…"));

  // they don't come: said under Accounts, with Try again; Reading still works
  accounts = "down";
  answer(DOWN);
  const err = await screen.findByText(/Couldn't load your accounts: The mail service did not answer/);
  assert.equal(err.getAttribute("role"), "alert");
  assert.ok(screen.getByRole("heading", { name: "Reading", level: 2 }));

  // back: Try again brings them
  accounts = "up";
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  assert.ok(await screen.findByRole("button", { name: /Work/ }));
  absent(screen.queryByText(/Couldn't load your accounts/));
});

test("the Settings window opened at an account that can't be loaded says so on the page, not a blank page", async () => {
  mockApi({ "GET /accounts": DOWN });
  show(<SettingsWindow initial={{ kind: "account", id: "acc1", tab: "account" }} />);
  const notes = await screen.findAllByText(/Couldn't load your accounts: The mail service did not answer/);
  assert.equal(notes.length, 2, "in the menu and on the page");
});

// ---------------------------------------------------------------- Sync and search

const SYNC = { months: null, default: 24, olderOnServer: 3412 };
const OFFLINE = { days: 90, attachments: false, defaultDays: 90 };
const WATCH = { extra: 2, max: 2, mode: "extra", folders: ["Lists"] };
const INDEX = { enabled: true, total: 18240, indexed: 18240, running: false };
const syncRoutes = (over: Routes = {}): Routes => ({
  "GET /accounts/acc1/sync-window": SYNC, "GET /accounts/acc1/offline": OFFLINE, "GET /accounts/acc1/watch": WATCH, "GET /accounts/acc1/index": INDEX, ...over,
});

test("Sync and search when the service doesn't answer: one message for the page, no made-up values, one Try again", async () => {
  let down = true;
  const either = (ok: unknown) => () => (down ? DOWN : ok);
  mockApi({
    "GET /accounts/acc1/sync-window": either(SYNC), "GET /accounts/acc1/offline": either(OFFLINE),
    "GET /accounts/acc1/watch": either(WATCH), "GET /accounts/acc1/index": either(INDEX),
  });
  show(<IndexSettings account={ACCOUNT} onChanged={() => {}} />);
  await waitFor(() => assert.equal(screen.getAllByText("Not loaded.").length, 4));
  assert.equal(screen.getAllByText(/couldn't be loaded/).length, 1, "said once, not once a card");
  absent(screen.queryByRole("combobox"), "no choice showing a value that wasn't loaded");
  absent(screen.queryByRole("checkbox"));

  down = false;
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  await waitFor(() => assert.equal(screen.getAllByRole("combobox").length, 3));
  absent(screen.queryByText("Not loaded."));
  absent(screen.queryByText(/couldn't be loaded/));
});

test("Sync and search writes big numbers one way: 18,240 of 18,240, and 3,412 older messages", async () => {
  mockApi(syncRoutes());
  show(<IndexSettings account={ACCOUNT} onChanged={() => {}} />);
  assert.ok(await screen.findByText(/18,240 of 18,240 messages indexed \(100%\)/));
  assert.ok(await screen.findByText("3,412 older messages are still only on the server."));
});

test("a server that announces every folder: no Extra connections choice, which would change nothing", async () => {
  mockApi(syncRoutes({ "GET /accounts/acc1/watch": { ...WATCH, mode: "notify", folders: [] } }));
  show(<IndexSettings account={ACCOUNT} onChanged={() => {}} />);
  assert.ok(await screen.findByText(/announces new mail in every folder over one connection/));
  absent(screen.queryByRole("combobox", { name: "Extra connections" }));
});

test("a server without NOTIFY: Extra connections can be chosen", async () => {
  const calls = mockApi(syncRoutes({ "PUT /accounts/acc1/watch": { ...WATCH, extra: 1 } }));
  show(<IndexSettings account={ACCOUNT} onChanged={() => {}} />);
  const extra = await screen.findByRole("combobox", { name: "Extra connections" }) as HTMLSelectElement;
  await waitFor(() => assert.equal(extra.disabled, false));
  fireEvent.change(extra, { target: { value: "1" } });
  await waitFor(() => assert.deepEqual(writes(calls), [{ method: "PUT", path: "/accounts/acc1/watch", body: { extra: 1 } }]));
});

// ---------------------------------------------------------------- Account and servers

const accountRoutes: Routes = { "GET /accounts/acc1/authserv": { ids: [], host: "imap.example.com", environment: [], suggestion: null, trusted: [] } };

test("Account and servers: the name and a server changed together bring up one save bar, not two", async () => {
  mockApi(accountRoutes);
  show(<ShowSettings start={{ kind: "account", id: "acc1", tab: "account" }} />);
  type(await screen.findByRole("textbox", { name: "Account name" }), "Job");
  type(screen.getByRole("textbox", { name: "Incoming mail (IMAP) server" }), "imap2.example.com");
  await screen.findByText("Test the new connection settings, then save");
  assert.equal(screen.getAllByRole("group", { name: "Unsaved changes" }).length, 1);
});

test("Account and servers: a mail server name that mail hasn't confirmed yet is said to be so", async () => {
  mockApi(accountRoutes);
  const { unmount } = show(<ShowSettings start={{ kind: "account", id: "acc1", tab: "account" }} />);
  await screen.findByText(/Not confirmed yet: .* writes the name imap\.example\.com/);
  unmount();
  mockApi({ "GET /accounts/acc1/authserv": { ids: [], host: "imap.example.com", environment: [], suggestion: null, trusted: ["imap.example.com"] } });
  show(<ShowSettings start={{ kind: "account", id: "acc1", tab: "account" }} />);
  await screen.findByText(/Leave it empty to use the incoming mail server's name \(imap/);
  assert.equal(screen.queryByText(/Not confirmed yet/), null);
});

test("Account and servers: a mail server name typed and not saved is asked about before leaving the page", async () => {
  mockApi(accountRoutes);
  show(<ShowSettings start={{ kind: "account", id: "acc1", tab: "account" }} />);
  const name = await screen.findByRole("textbox", { name: "Mail server name" }) as HTMLInputElement;
  await waitFor(() => assert.equal(name.disabled, false));
  type(name, "mx.example.com");
  fireEvent.click(screen.getByRole("button", { name: "Reading" }));
  assert.ok(await screen.findByText("Discard your changes to the mail server name?"));
  fireEvent.click(screen.getByRole("button", { name: "Keep editing" }));
  await waitFor(() => assert.equal((screen.getByRole("textbox", { name: "Mail server name" }) as HTMLInputElement).value, "mx.example.com"));
});

// ---------------------------------------------------------------- what the buttons say

test("a template's Rename and Remove buttons say which template", async () => {
  mockApi({ "GET /templates": [{ id: "t1", name: "Thanks", subject: "Thank you", html: "", text: "" }] });
  show(<ShowSettings start={{ kind: "writing" }} />);
  assert.ok(await screen.findByRole("button", { name: "Rename Thanks…" }));
  assert.ok(screen.getByRole("button", { name: "Remove Thanks…" }));
});
