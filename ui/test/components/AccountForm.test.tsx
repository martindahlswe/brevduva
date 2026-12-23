// Adding and editing a mail account (ui/src/AccountForm.tsx): what has to be filled in before it can be sent, and the
// requests it sends: the server lookup, the connection test, then the account itself.
import { test } from "node:test";
import assert from "node:assert/strict";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import type { AccountSummary } from "../../shared/src/index.ts";
import { AccountForm } from "../../src/AccountForm.tsx";
import { absent, mockApi, show, writes, type Call, type Routes } from "./helpers.tsx";

const NO_PRESETS = { allowCustom: true, suggested: null, user: { uid: "", email: "", name: "" }, servers: [] };
const OK = { imap: { ok: true }, smtp: { ok: true } };
const ACCOUNT: AccountSummary = {
  id: "acc1", name: "Work", email: "anna@example.com", identities: [], indexBodies: false, supportsAcl: false, createdAt: "2026-01-01T00:00:00Z",
  imap: { host: "imap.example.com", port: 993, security: "tls", username: "anna@example.com" },
  smtp: { host: "smtp.example.com", port: 465, security: "tls", username: "anna@example.com" },
};

/** A box by its accessible name (by its label, not its role: password boxes have none). */
const input = (name: string) => {
  const el = document.querySelector<HTMLInputElement>(`input[aria-label="${name}"]`);
  assert.ok(el, `no box named ${name}`);
  return el;
};
const password = input;
const type = (el: HTMLElement, value: string) => fireEvent.change(el, { target: { value } });

function add(routes: Routes) {
  const calls = mockApi(routes);
  const done: AccountSummary[] = [];
  show(<AccountForm mode="add" onDone={(a) => done.push(a)} onCancel={() => {}} />);
  return { calls, done, addButton: () => screen.getByRole("button", { name: "Add account" }) as HTMLButtonElement };
}

test("adding: the address is looked up, and the account is tested, added and synced", async () => {
  const f = add({
    "/mail-presets": NO_PRESETS,
    "/mail-presets/lookup": { domain: "example.com", found: { source: "autoconfig", from: "https://autoconfig.example.com/mail/config-v1.1.xml", name: "Example Mail", username: "email",
      imap: { host: "imap.example.com", port: 993, security: "tls" }, smtp: { host: "smtp.example.com", port: 465, security: "tls" } } },
    "POST /accounts/test": OK,
    "POST /accounts": { ...ACCOUNT, id: "new1" },
    "POST /accounts/new1/sync": undefined,
  });
  assert.ok(f.addButton().disabled, "nothing filled in yet");
  type(input("Email address"), "anna@example.com");
  fireEvent.blur(input("Email address"));
  await screen.findByText(/Found the servers for Example Mail \(imap\.example\.com:993 and smtp\.example\.com:465\)/);
  type(password("Mail password"), "secret");
  assert.ok(f.addButton().disabled, "the sender's name is still missing");
  type(input("Your name"), "Anna Berg");
  assert.ok(!f.addButton().disabled);

  fireEvent.click(f.addButton());
  await waitFor(() => assert.equal(f.done.length, 1));
  const server = (host: string, port: number) => ({ host, port, security: "tls", username: "anna@example.com", password: "secret" });
  assert.deepEqual(writes(f.calls), [
    { method: "POST", path: "/accounts/test", body: { imap: server("imap.example.com", 993), smtp: server("smtp.example.com", 465) } },
    // no account name given: the address is its name
    { method: "POST", path: "/accounts", body: { name: "anna@example.com", senderName: "Anna Berg", email: "anna@example.com", imap: server("imap.example.com", 993), smtp: server("smtp.example.com", 465) } },
    { method: "POST", path: "/accounts/new1/sync", body: undefined },
  ]);
  assert.ok(f.calls.some((c) => c.path === "/mail-presets/lookup?email=anna%40example.com"));
});

/** A lookup that answers each address with servers in its own domain; `held` keeps an answer back until it is let go. */
const own = (domain: string, user = "email") => ({ domain, found: { source: "autoconfig", from: "x", username: user,
  imap: { host: `imap.${domain}`, port: 993, security: "tls" }, smtp: { host: `smtp.${domain}`, port: 465, security: "tls" } } });
const domainOf = (c: Call) => decodeURIComponent(c.path.split("@").pop()!.split("%40").pop()!);
const addingRoutes = (lookup: (c: Call) => unknown): Routes => ({
  "/mail-presets": NO_PRESETS, "/mail-presets/lookup": lookup, "POST /accounts/test": OK,
  "POST /accounts": { ...ACCOUNT, id: "new3" }, "POST /accounts/new3/sync": undefined,
});
const leave = (address: string) => { type(input("Email address"), address); fireEvent.blur(input("Email address")); };
/** Every server and user name sent, once each. */
const sentTo = (calls: Call[]) => [...new Set(writes(calls).filter((c) => c.body).flatMap((c) => [c.body.imap.host, c.body.smtp.host, c.body.imap.username, c.body.smtp.username]))];

test("adding: a corrected address is looked up again, and only its own servers are used", async () => {
  for (const user of ["email", "local"]) for (const passwordFirst of [false, true]) {
    const f = add(addingRoutes((c) => own(domainOf(c), user)));
    leave("anna@first.example");
    await screen.findByText(/imap\.first\.example/);
    if (passwordFirst) { type(password("Mail password"), "secret"); type(input("Your name"), "Anna"); assert.ok(!f.addButton().disabled); }
    type(input("Email address"), "ann@second.example");
    assert.ok(f.addButton().disabled, "nothing to sign in to until the new address is looked up");
    absent(screen.queryByText(/first\.example/));
    fireEvent.blur(input("Email address"));
    await screen.findByText(/imap\.second\.example/);
    type(password("Mail password"), "secret"); type(input("Your name"), "Anna");
    fireEvent.click(f.addButton());
    await waitFor(() => assert.equal(f.done.length, 1));
    assert.deepEqual(sentTo(f.calls), ["imap.second.example", "smtp.second.example", user === "email" ? "ann@second.example" : "ann"]);
    cleanup();
  }
});

test("adding: a late answer, or a late failure, for the address before is not used", async () => {
  for (const late of [own("first.example"), { status: 500, error: "Too late" }]) {
    let answer = (_: unknown) => {};
    const f = add(addingRoutes((c) => (domainOf(c) === "first.example" ? new Promise((done) => { answer = done; }) : own(domainOf(c)))));
    leave("anna@first.example");
    await waitFor(() => assert.ok(f.calls.some((c) => c.path.includes("first.example"))));
    leave("anna@second.example");
    await screen.findByText(/imap\.second\.example/);
    await act(async () => { answer(late); });
    screen.getByText(/imap\.second\.example/);
    absent(screen.queryByText(/first\.example|Too late/));
    type(password("Mail password"), "secret"); type(input("Your name"), "Anna");
    fireEvent.click(f.addButton());
    await waitFor(() => assert.equal(f.done.length, 1));
    assert.deepEqual(sentTo(f.calls), ["imap.second.example", "smtp.second.example", "anna@second.example"]);
    cleanup();
  }
});

test("adding: servers entered by hand stay when the address changes, and the user name filled in follows it", async () => {
  const f = add(addingRoutes((c) => ({ domain: domainOf(c), found: null })));
  leave("anna@first.example");
  await screen.findByText(/No published settings for first\.example/);
  type(input("Incoming mail (IMAP) server"), "mail.example.net");
  type(input("Outgoing mail (SMTP) server"), "mail.example.net");
  type(input("Outgoing mail (SMTP) user name"), "relay7");
  leave("anna@second.example");
  assert.equal(input("Incoming mail (IMAP) server").value, "mail.example.net");
  assert.equal(input("Incoming mail (IMAP) user name").value, "anna@second.example");
  assert.equal(input("Outgoing mail (SMTP) server").value, "mail.example.net");
  assert.equal(input("Outgoing mail (SMTP) user name").value, "relay7");
});

test("adding: when the servers don't answer, nothing is added and the reason shows", async () => {
  const f = add({
    "/mail-presets": NO_PRESETS,
    "/mail-presets/lookup": { domain: "example.com", found: null },
    "POST /accounts/test": { imap: { ok: false, error: "Login failed" }, smtp: { ok: true } },
  });
  type(input("Email address"), "anna@example.com");
  fireEvent.blur(input("Email address"));
  // nothing published: the servers are entered by hand
  await screen.findByText(/No published settings for example.com/);
  type(input("Incoming mail (IMAP) server"), "mail.example.com");
  type(input("Outgoing mail (SMTP) server"), "mail.example.com");
  type(password("Mail password"), "secret");
  type(input("Your name"), "Anna");
  fireEvent.click(f.addButton());
  await screen.findByText(/failed: Login failed/);
  assert.deepEqual(writes(f.calls).map((c) => c.path), ["/accounts/test"]);
  assert.equal(f.done.length, 0);
});

test("adding: servers found without encryption are shown with a warning, not taken silently", async () => {
  add({
    "/mail-presets": NO_PRESETS,
    "/mail-presets/lookup": { domain: "example.com", found: { source: "autoconfig", from: "x", username: "local",
      imap: { host: "imap.example.com", port: 143, security: "none" }, smtp: { host: "smtp.example.com", port: 25, security: "none" } } },
  });
  type(input("Email address"), "anna@example.com");
  fireEvent.blur(input("Email address"));
  await screen.findByText(/don't encrypt the connection/);
  // shown in the manual fields, with the login the provider uses (the part before @)
  assert.equal(input("Incoming mail (IMAP) server").value, "imap.example.com");
  assert.equal(input("Incoming mail (IMAP) user name").value, "anna");
});

test("adding: a provider preset fills in its servers", async () => {
  add({ "/mail-presets": NO_PRESETS });
  fireEvent.click(screen.getByText("Set up servers manually"));
  const details = document.querySelector("details")!;
  details.open = true; fireEvent(details, new Event("toggle"));
  fireEvent.change(await screen.findByRole("combobox", { name: "Provider preset" }), { target: { value: "Fastmail" } });
  assert.equal(input("Incoming mail (IMAP) server").value, "imap.fastmail.com");
  assert.equal(input("Outgoing mail (SMTP) server").value, "smtp.fastmail.com");
});

test("adding: servers set up by the administrator need only the address and password, signing in as the user", async () => {
  const f = add({
    "/mail-presets": { allowCustom: false, suggested: null, user: { uid: "anna.b", email: "anna@corp.example", name: "Anna Berg" },
      servers: [{ id: "corp", name: "Corp mail", domains: ["corp.example"], username: "uid", imap: { host: "imap.corp.example", port: 993, security: "tls" }, smtp: { host: "smtp.corp.example", port: 587, security: "starttls" } }] },
    "POST /accounts/test": OK,
    "POST /accounts": { ...ACCOUNT, id: "new2" },
    "POST /accounts/new2/sync": undefined,
  });
  await screen.findByText("Corp mail", { selector: "h3" });
  // signing in with the user's id on that server (filled in once the servers are chosen)
  await screen.findByText("anna.b", { selector: "b" });
  // the address and name come from the installation; the servers are not shown at all
  assert.equal(input("Email address").value, "anna@corp.example");
  assert.equal(input("Your name").value, "Anna Berg");
  absent(screen.queryByText("Set up servers manually"));
  type(password("Mail password"), "pw");
  assert.ok(!f.addButton().disabled);
  fireEvent.click(f.addButton());
  await waitFor(() => assert.equal(f.done.length, 1));
  const sent = writes(f.calls).find((c) => c.path === "/accounts")!.body;
  assert.deepEqual(sent.imap, { host: "imap.corp.example", port: 993, security: "tls", username: "anna.b", password: "pw" });
  assert.deepEqual(sent.smtp, { host: "smtp.corp.example", port: 587, security: "starttls", username: "anna.b", password: "pw" });
});

test("details: a new label is saved with the servers as they are, the passwords left blank (kept)", async () => {
  const calls = mockApi({ "PATCH /accounts/acc1": { ...ACCOUNT, name: "Job" } });
  const done: AccountSummary[] = [];
  show(<AccountForm mode="details" account={ACCOUNT} onDone={(a) => done.push(a)} />);
  absent(screen.queryByRole("group", { name: "Unsaved changes" }), "nothing to save before a change");
  type(input("Account name"), "Job");
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => assert.equal(done.length, 1));
  assert.deepEqual(writes(calls), [{ method: "PATCH", path: "/accounts/acc1", body: {
    name: "Job", email: "anna@example.com", imap: { ...ACCOUNT.imap, password: "" }, smtp: { ...ACCOUNT.smtp, password: "" } } }]);
  await screen.findByText("Account details saved");
});

test("details: an empty name can't be saved", () => {
  mockApi();
  show(<AccountForm mode="details" account={ACCOUNT} onDone={() => {}} />);
  type(input("Account name"), "");
  assert.ok((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled);
});

test("servers: a changed server must be tested before it can be saved; the test is sent for this account", async () => {
  const calls = mockApi({ "POST /accounts/test": OK, "PATCH /accounts/acc1": ACCOUNT });
  const done: AccountSummary[] = [];
  show(<AccountForm mode="servers" account={ACCOUNT} onDone={(a) => done.push(a)} />);
  type(input("Incoming mail (IMAP) server"), "imap2.example.com");
  await screen.findByText("Test the new connection settings, then save");
  // the local copy of the mailbox starts over on another server: said before saving
  await screen.findByText(/local mail index will be rebuilt/);
  const save = screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;
  assert.ok(save.disabled);
  fireEvent.click(screen.getByRole("button", { name: "Test connection" }));
  await waitFor(() => assert.ok(!save.disabled));
  assert.deepEqual(writes(calls)[0], { method: "POST", path: "/accounts/test", body: { accountId: "acc1",
    imap: { ...ACCOUNT.imap, host: "imap2.example.com", password: "" }, smtp: { ...ACCOUNT.smtp, password: "" } } });
  // changing anything again needs a new test
  type(input("Incoming mail (IMAP) port"), "1993");
  await waitFor(() => assert.ok(save.disabled));
  fireEvent.click(screen.getByRole("button", { name: "Test connection" }));
  await waitFor(() => assert.ok(!save.disabled));
  fireEvent.click(save);
  await waitFor(() => assert.equal(done.length, 1));
  assert.deepEqual(writes(calls).at(-1)!.body.imap, { ...ACCOUNT.imap, host: "imap2.example.com", port: 1993, password: "" });
});

test("servers: a failed test shows each server's answer and keeps Save off", async () => {
  mockApi({ "POST /accounts/test": { imap: { ok: true, capabilities: { condstore: true, qresync: false, idle: true, move: true } }, smtp: { ok: false, error: "Connection refused" } } });
  show(<AccountForm mode="servers" account={ACCOUNT} onDone={() => {}} />);
  type(password("Outgoing mail (SMTP) password"), "new");
  fireEvent.click(screen.getByRole("button", { name: "Test connection" }));
  await screen.findByText(/failed: Connection refused/);
  assert.ok(screen.getByText("QRESYNC ✕"));
  assert.ok((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled);
});
