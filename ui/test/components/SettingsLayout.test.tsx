// Settings' layout (1.6.2), in the desktop app: one topic a page (Notifications, Privacy, Appearance and Keyboard apart,
// the old page ids still opening the pages they meant), one card a Nextcloud with one way to end it and Talk's app
// choice under Talk, and settings few people need folded away as Advanced unless they aren't the usual ones.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import type { AccountSummary } from "../../shared/src/index.ts";
import { absent, mockApi, show, type Routes } from "./helpers.tsx";

// the desktop app's bridge, before the screens' modules read it (embed.ts takes it once, when it loads)
(window as any).brevduvaDesktop = {
  native: { platform: "darwin" }, onNavigate: () => {},
  talkApps: async () => ({ hubbub: true, talk: "/Applications/Nextcloud Talk.app", choice: null }), setTalkApp: async () => {},
};
const { Settings } = await import("../../src/Settings.tsx");
const { setNc } = await import("../../src/nc.ts");
type Page = import("../../src/Settings.tsx").SettingsPage;

const ACCOUNT: AccountSummary = {
  id: "acc1", name: "Work", email: "anna@example.com", identities: [], indexBodies: false, supportsAcl: false, createdAt: "2026-01-01T00:00:00Z",
  imap: { host: "imap.example.com", port: 993, security: "tls", username: "anna@example.com" },
  smtp: { host: "smtp.example.com", port: 465, security: "tls", username: "anna@example.com" },
};
const conn = (id: string, main: boolean, label = "") => ({ id, label, baseUrl: `https://${id}.example.com`, host: `${id}.example.com`, user: "anna", email: "", main, valid: true });
const ONE = { available: true, connected: true, valid: true, user: "anna", baseUrl: "https://cloud.example.com", connections: [conn("cloud", true)], accounts: {} };
const NOTIFY = { mutedAccounts: [], vipOnlyAccounts: [], folders: {}, eventReminders: true, replyDelay: 0, quiet: { on: false, from: "22:00", to: "07:00", days: [], allDay: [], vipsThrough: true } };
const BASE: Routes = { "GET /prefs": { notifyNewMail: true }, "GET /desktop/notify": NOTIFY, "GET /vips": { vips: [], total: 0, unseen: 0 }, "GET /nextcloud": ONE };

function ShowSettings({ start }: { start: Page }) {
  const [page, setPage] = useState<Page>(start);
  return <Settings accounts={[ACCOUNT]} page={page} onPage={setPage} onChanged={() => {}} onAdded={() => {}} onRemoved={() => {}} />;
}
const heading = (name: string) => screen.findByRole("heading", { name, level: 2 });

// ---------------------------------------------------------------- one topic a page

test("the menu has Notifications, Privacy, Appearance and Keyboard as pages of their own", async () => {
  mockApi(BASE);
  show(<ShowSettings start={{ kind: "reading" }} />);
  const menu = screen.getByRole("navigation", { name: "Settings" });
  for (const name of ["Reading", "Writing", "Notifications", "Privacy", "Appearance", "Keyboard", "Smart features"]) assert.ok(within(menu).getByRole("button", { name }), name);
  absent(within(menu).queryByRole("button", { name: "Notifications and privacy" }));
});

test("Notifications has notifications, quiet hours and VIPs; Privacy has none of them", async () => {
  mockApi(BASE);
  show(<ShowSettings start={{ kind: "notifications" }} />);
  await heading("Notifications");
  assert.ok(await screen.findByRole("heading", { name: "Quiet hours" }));
  assert.ok(await screen.findByRole("heading", { name: "VIPs" }));
  absent(screen.queryByRole("heading", { name: "Privacy", level: 3 }));

  fireEvent.click(screen.getByRole("button", { name: "Privacy" }));
  await heading("Privacy");
  assert.ok(screen.getByRole("checkbox", { name: /Remember my last view/ }));
  absent(screen.queryByRole("heading", { name: "Quiet hours" }));
  absent(screen.queryByRole("heading", { name: "Notifications" }));
});

test("the old page ids still open what they meant: privacy is Privacy, look is Appearance", async () => {
  mockApi(BASE);
  show(<ShowSettings start={{ kind: "privacy" }} />);
  await heading("Privacy");
  fireEvent.click(screen.getByRole("button", { name: "Appearance" }));
  await heading("Appearance");
});

test("Appearance has the theme, language and dates, and no shortcut list; Keyboard has the shortcuts", async () => {
  mockApi(BASE);
  show(<ShowSettings start={{ kind: "look" }} />);
  await heading("Appearance");
  assert.ok(screen.getByRole("heading", { name: "Language and dates" }));
  absent(screen.queryByRole("heading", { name: "Shortcuts in Brevduva" }));
  fireEvent.click(screen.getByRole("button", { name: "Keyboard" }));
  await heading("Keyboard");
  assert.ok(screen.getByRole("heading", { name: "Shortcuts in Brevduva" }));
});

// ---------------------------------------------------------------- Nextcloud

test("one Nextcloud: one card with its address and one Disconnect, Talk's app under Talk", async () => {
  mockApi(BASE);
  setNc(ONE);
  show(<ShowSettings start={{ kind: "nextcloud" }} />);
  const card = (await screen.findByRole("heading", { name: "Your Nextcloud" })).closest("section")!;
  assert.ok(within(card).getByText("https://cloud.example.com"));
  assert.ok(within(card).getByText("Connected as anna"));
  assert.equal(within(card).getAllByRole("button").length, 1, "one way to end it");
  assert.ok(within(card).getByRole("button", { name: "Disconnect…" }));
  absent(screen.queryByRole("button", { name: /^Remove/ }), "no Remove beside Disconnect");
  absent(screen.queryByRole("heading", { name: "Main Nextcloud address" }));
  // Talk's app choice sits with Talk in Used for, not in a card of its own
  const used = screen.getByRole("heading", { name: "Used for" }).closest("section")!;
  assert.ok(await within(used).findByRole("combobox", { name: "Open conversations in" }));
  absent(screen.queryByRole("heading", { name: "Nextcloud Talk" }));
});

test("one Nextcloud, not connected: connect to it, or change or remove its address", async () => {
  mockApi({ ...BASE, "GET /nextcloud": { ...ONE, connected: false, connections: [] } });
  setNc({ ...ONE, connected: false, connections: [] });
  show(<ShowSettings start={{ kind: "nextcloud" }} />);
  await screen.findByRole("heading", { name: "Your Nextcloud" });
  assert.ok(screen.getByRole("button", { name: /Connect to Nextcloud/ }));
  assert.ok(screen.getByRole("button", { name: "Change address…" }));
  assert.ok(screen.getByRole("button", { name: "Remove address" }));
  absent(screen.queryByRole("button", { name: "Disconnect…" }));
});

test("several Nextclouds: a card each, the main one marked and carrying its address; no separate address card", async () => {
  const many = { ...ONE, connections: [conn("cloud", true), conn("club", false, "Club")] };
  mockApi({ ...BASE, "GET /nextcloud": many });
  setNc(many);
  show(<ShowSettings start={{ kind: "nextcloud" }} />);
  const main = (await screen.findByText("Main", { selector: ".chip" })).closest("section")!;
  assert.ok(within(main).getByText("cloud.example.com", { selector: ".nc-conn-host" }));
  assert.ok(within(main).getByRole("button", { name: "Change address…" }));
  const club = screen.getByRole("heading", { name: /^Club/ }).closest("section")!;
  absent(within(club).queryByRole("button", { name: "Change address…" }), "only the main one's address is entered here");
  absent(screen.queryByRole("heading", { name: "Main Nextcloud address" }));
  absent(screen.queryByRole("heading", { name: "Your Nextcloud" }));
});

// ---------------------------------------------------------------- Advanced, folded

const AUTHSERV = { ids: [], host: "imap.example.com", environment: [], suggestion: null, trusted: [] };
const foldOf = (name: string) => screen.getByText(name, { selector: ".fold-card-title" }).closest("details")!;

test("the mail server name is folded away as Advanced, and open when one is set", async () => {
  mockApi({ ...BASE, "GET /accounts/acc1/authserv": AUTHSERV });
  const first = show(<ShowSettings start={{ kind: "account", id: "acc1", tab: "account" }} />);
  await screen.findByRole("textbox", { name: "Mail server name" });
  await waitFor(() => assert.equal(foldOf("Mail server name").open, false));
  first.unmount();

  mockApi({ ...BASE, "GET /accounts/acc1/authserv": { ...AUTHSERV, ids: ["mx.example.com"] } });
  show(<ShowSettings start={{ kind: "account", id: "acc1", tab: "account" }} />);
  await waitFor(() => assert.equal(foldOf("Mail server name").open, true));
});

test("an account's port and security are folded under the server, and shown when the connection isn't encrypted", async () => {
  mockApi({ ...BASE, "GET /accounts/acc1/authserv": AUTHSERV });
  const first = show(<ShowSettings start={{ kind: "account", id: "acc1", tab: "account" }} />);
  const fold = (await screen.findAllByText("Port and security"))[0]!.closest("details")!;
  assert.equal(fold.open, false);
  assert.ok(within(fold).getByText("993 · SSL/TLS"));
  first.unmount();

  const plain = { ...ACCOUNT, imap: { ...ACCOUNT.imap, port: 143, security: "none" as const } };
  mockApi({ ...BASE, "GET /accounts/acc1/authserv": AUTHSERV });
  show(<Settings accounts={[plain]} page={{ kind: "account", id: "acc1", tab: "account" }} onPage={() => {}} onChanged={() => {}} onAdded={() => {}} onRemoved={() => {}} />);
  await screen.findAllByText("Port and security");
  assert.equal(screen.getAllByText("Port and security")[0]!.closest("details")!.open, true);
});

test("Extra connections is folded as Advanced at the recommended value, open when it was changed", async () => {
  const routes = (extra: number): Routes => ({ ...BASE,
    "GET /accounts/acc1/sync-window": { months: null, default: 24, olderOnServer: 0 }, "GET /accounts/acc1/offline": { days: 90, attachments: false, defaultDays: 90 },
    "GET /accounts/acc1/watch": { extra, max: 2, mode: "extra", folders: [] }, "GET /accounts/acc1/index": { enabled: false, total: 0, indexed: 0, running: false } });
  mockApi(routes(2));
  const first = show(<ShowSettings start={{ kind: "account", id: "acc1", tab: "search" }} />);
  await screen.findByRole("combobox", { name: "Extra connections" });
  await waitFor(() => assert.equal(foldOf("New mail in other folders").open, false));
  first.unmount();
  mockApi(routes(0));
  show(<ShowSettings start={{ kind: "account", id: "acc1", tab: "search" }} />);
  await waitFor(() => assert.equal(foldOf("New mail in other folders").open, true));
});

// ---------------------------------------------------------------- searching

test("searching: the cards found replace the menu; choosing one opens its page and points at the card", async () => {
  mockApi(BASE);
  show(<ShowSettings start={{ kind: "reading" }} />);
  const box = screen.getByRole("searchbox", { name: "Search settings" });
  fireEvent.change(box, { target: { value: "do not disturb" } });
  const list = screen.getByRole("list", { name: "Settings found" });
  absent(screen.queryByRole("button", { name: "Smart features" }), "the menu makes way for the results");
  fireEvent.click(within(list).getByRole("button", { name: /Quiet hours/ }));
  await heading("Notifications");
  const card = (await screen.findByRole("heading", { name: "Quiet hours" })).closest("section")!;
  await waitFor(() => assert.ok(card.classList.contains("search-found")));
  // Escape gives the menu back
  fireEvent.keyDown(box, { key: "Escape" });
  assert.ok(screen.getByRole("button", { name: "Smart features" }));
});

test("searching: nothing found says so; an account's card opens on an account, folded cards open", async () => {
  mockApi({ ...BASE, "GET /accounts/acc1/authserv": AUTHSERV });
  show(<ShowSettings start={{ kind: "reading" }} />);
  const box = screen.getByRole("searchbox", { name: "Search settings" });
  fireEvent.change(box, { target: { value: "zzzz" } });
  assert.ok(screen.getByText("No settings match “zzzz”."));
  fireEvent.change(box, { target: { value: "dkim" } });
  fireEvent.keyDown(box, { key: "Enter" });
  await heading("Work · Account and servers");
  await waitFor(() => { const fold = foldOf("Mail server name"); assert.equal(fold.open, true); assert.ok(fold.classList.contains("search-found")); });
});

// ---------------------------------------------------------------- server-backed cards: loading, failing, Try again

const DOWN = { status: 503, error: "The calendar service did not answer" };

test("a card the server doesn't answer for says so with Try again, and loads when it answers", async () => {
  let down = true;
  mockApi({ ...BASE, "GET /calendar/settings": () => (down ? DOWN : { defaultReminder: 15 }), "GET /dav/accounts": [{ id: "d1", name: "Calendars", url: "https://dav.example.com", username: "anna", useNextcloud: false, calendars: [], addressBooks: [] }], "GET /calendar/subscriptions": [], "GET /calendar/calendars": [] });
  show(<ShowSettings start={{ kind: "dav" }} />);
  const card = (await screen.findByRole("heading", { name: "Reminders" })).closest("section")!;
  assert.ok(await within(card).findByText(/Couldn't load this: The calendar service did not answer/));
  absent(within(card).queryByRole("combobox"));
  // the other cards on the page are there meanwhile
  assert.ok(screen.getByRole("heading", { name: "Subscribed calendars" }));
  down = false;
  fireEvent.click(within(card).getByRole("button", { name: "Try again" }));
  assert.ok(await within(card).findByRole("combobox", { name: "Default reminder for new events" }));
  absent(within(card).queryByRole("alert"));
});

test("the mail server name, folded away, opens to say it couldn't be loaded", async () => {
  mockApi({ ...BASE, "GET /accounts/acc1/authserv": { status: 503, error: "No answer" } });
  show(<ShowSettings start={{ kind: "account", id: "acc1", tab: "account" }} />);
  await waitFor(() => assert.equal(foldOf("Mail server name").open, true));
  assert.ok(within(foldOf("Mail server name")).getByText(/Couldn't load this: No answer/));
  assert.ok(within(foldOf("Mail server name")).getByRole("button", { name: "Try again" }));
});

// ---------------------------------------------------------------- Calendars and contacts

test("a calendar server that isn't signed in to says why, and can be disconnected", async () => {
  const error = "This server was saved with an http:// address. Over plain http your password would travel unencrypted, so Brevduva does not sign in to it. Disconnect it under Settings and connect it again with its https:// address.";
  const server = (id: string, name: string, error: string | null) => ({ id, name, url: `https://${id}.example.com/`, username: "anna", useNextcloud: false, error, calendars: [], addressBooks: [] });
  mockApi({ ...BASE, "GET /dav/accounts": [server("a", "Old server", error), server("b", "Good server", null)] });
  show(<ShowSettings start={{ kind: "dav" }} />);
  const card = (await screen.findByRole("heading", { name: "Old server" })).closest("section")!;
  assert.equal(within(card).getByRole("alert").textContent, error);
  assert.ok(within(card).getByRole("button", { name: "Disconnect…" }));
  absent(within(screen.getByRole("heading", { name: "Good server" }).closest("section")!).queryByRole("alert"));
});
