// Starts the built app (pnpm build first) in a data folder of its own, against a stand-in for GitHub's API, and checks
// that it comes up (database, service, window with the web app) and finds the newer release. Run: pnpm test:app
import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { _electron as electron } from "playwright-core";

/** The end of each of the app's logs, so a failure in CI says what the app ran into. */
function printLogs(dir: string) {
  if (!existsSync(dir)) return console.log(`(no logs folder at ${dir})`);
  for (const f of readdirSync(dir)) console.log(`---- ${f}\n${readFileSync(join(dir, f), "utf8").split("\n").slice(-60).join("\n")}`);
}

test("the app starts, shows the mail app and finds a newer release", { timeout: 240_000 }, async () => {
  const asked: string[] = [];
  const github = createServer((req, res) => {
    asked.push(req.url ?? "");
    res.setHeader("content-type", "application/json");
    res.end(JSON.stringify({ tag_name: "v99.0.0", html_url: "https://example.invalid/release", assets: [] }));
  });
  await new Promise<void>((r) => github.listen(0, "127.0.0.1", r));
  const root = mkdtempSync(join(tmpdir(), "brevduva-app-"));
  // an older version ran here before: this start is the first after an update
  mkdirSync(join(root, "Brevduva (development)"), { recursive: true });
  writeFileSync(join(root, "Brevduva (development)", "config.json"), JSON.stringify({ lastVersion: "0.0.1" }));
  const version = JSON.parse(readFileSync(join(import.meta.dirname, "..", "package.json"), "utf8")).version as string;
  const app = await electron.launch({
    args: [...(process.platform === "linux" ? ["--no-sandbox"] : []), "."], // CI runners do not allow Chromium's sandbox
    env: { ...process.env, BREVDUVA_DATA_ROOT: root, BREVDUVA_UPDATE_API: `http://127.0.0.1:${(github.address() as { port: number }).port}`, BREVDUVA_UPDATE_DELAY: "1500" },
  });
  const logs = join(root, "Brevduva (development)", "logs");
  let ok = false;
  try {
    const win = await app.firstWindow();
    await win.waitForURL(/^http:\/\/127\.0\.0\.1:\d+\//, { timeout: 150_000 });
    // the web app talks to the service (with the window's token): the first-run screen asks for an account
    await win.locator("body").filter({ hasText: /account|IMAP|Add/i }).waitFor({ timeout: 60_000 });

    const deadline = Date.now() + 20_000;
    let labels: string[] = [];
    while (Date.now() < deadline) {
      labels = await app.evaluate(({ Menu }) => {
        const out: string[] = [];
        const walk = (m: Electron.Menu | null | undefined) => m?.items.forEach((i) => { out.push(i.label); walk(i.submenu); });
        walk(Menu.getApplicationMenu());
        return out;
      });
      if (labels.some((l) => l.includes("99.0.0"))) break;
      await new Promise((r) => setTimeout(r, 250));
    }
    assert.deepEqual(asked, ["/repos/martindahlswe/brevduva/releases/latest"]);
    // a development build cannot install it, so it offers the release page
    assert.ok(labels.includes("Download Brevduva 99.0.0…"), labels.join(" | "));
    assert.ok(labels.includes("Check for Updates Automatically"));

    // Settings where the system has them, with Cmd+, / Ctrl+,
    const settings = await app.evaluate(({ Menu }) => { const i = Menu.getApplicationMenu()?.getMenuItemById("settings"); return i && { label: i.label, accelerator: i.accelerator }; });
    assert.deepEqual(settings, { label: process.platform === "darwin" ? "Settings…" : process.platform === "win32" ? "Settings" : "Preferences", accelerator: "CmdOrCtrl+," });
    const dialog = win.getByRole("dialog", { name: "Settings" });
    await dialog.waitFor({ timeout: 10_000 }); // the first start shows the settings by itself (to add an account)
    await win.getByRole("button", { name: "Close settings" }).click();
    await dialog.waitFor({ state: "hidden", timeout: 10_000 });
    await app.evaluate(({ Menu }) => Menu.getApplicationMenu()?.getMenuItemById("settings")?.click());
    await dialog.waitFor({ timeout: 10_000 });
    await win.getByRole("button", { name: "Close settings" }).click();
    await dialog.waitFor({ state: "hidden", timeout: 10_000 });
    // the window says so too (once the settings it opens with on a first start are closed), with a button of Brevduva's own in the page's header (NCMail 0.11.1 keeps a place for it):
    // it drops the notice down; Later puts it away until something changes
    const notice = win.getByRole("region", { name: "Brevduva update" });
    const pill = win.getByRole("button", { name: "Update to 99.0.0" });
    await pill.waitFor({ timeout: 10_000 });
    assert.equal(await win.evaluate(() => document.getElementById("brevduva-update-notice")?.parentElement?.dataset.ncmailSlot), "header-end");
    assert.equal(await notice.isVisible(), false);
    await pill.click();
    await notice.getByRole("heading", { name: "Brevduva 99.0.0 is available." }).waitFor({ timeout: 10_000 });
    await notice.locator("p").getByText(`You have ${version}.`, { exact: true }).waitFor();
    for (const name of ["Download", "Release notes", "Later", "Close"]) await notice.getByRole("button", { name, exact: true }).waitFor();
    // Escape folds it away again, back to the button
    await notice.getByRole("button", { name: "Release notes" }).focus();
    await win.keyboard.press("Escape");
    await notice.waitFor({ state: "hidden", timeout: 10_000 });
    await pill.click();
    await notice.getByRole("button", { name: "Later" }).click();
    // behind it, the first start after the update says what changed (from this version's CHANGELOG section)
    await win.getByRole("button", { name: `What's new in ${version}` }).click({ timeout: 10_000 });
    await notice.getByRole("heading", { name: `Updated to ${version}` }).waitFor({ timeout: 10_000 });
    assert.ok(await notice.getByRole("listitem").count() >= 1);
    await notice.getByRole("button", { name: "All changes" }).waitFor();
    // Close puts it away, and it stays away
    await notice.getByRole("button", { name: "Close" }).click();
    await win.locator("#brevduva-update-notice").waitFor({ state: "detached", timeout: 10_000 });
    assert.match(readFileSync(join(root, "Brevduva (development)", "config.json"), "utf8"), new RegExp(`"lastVersion": "${version.replace(/\./g, "\\.")}"`));

    // the desktop app keeps the Mail, Calendar and Contacts switch (NCMail shows it only in a desktop app since 0.8.1)
    const views = win.getByRole("group", { name: "Mail, calendar or contacts" });
    for (const name of ["Mail", "Calendar", "Contacts"]) await views.getByRole("button", { name, exact: true }).waitFor({ timeout: 10_000 });
    // View > Contacts switches the window to Contacts
    await app.evaluate(({ Menu }) => Menu.getApplicationMenu()?.getMenuItemById("view-contacts")?.click());
    await win.getByRole("button", { name: "Contacts", exact: true, pressed: true }).waitFor({ timeout: 10_000 });
    // Contacts shows New contact, or (since NCMail 0.8.5) offers to connect an address book while none is connected
    await win.getByRole("button", { name: "New contact" }).or(win.getByRole("button", { name: "Connect an address book" })).first().waitFor({ timeout: 10_000 });
    // the computer's certificates were handed to the service (an empty file where the system keeps none)
    // (reading them can take a while, PowerShell on Windows in particular: wait as long as the app's own 30 s limit)
    const certs = join(root, "Brevduva (development)", "trusted-certs.pem");
    for (let t = Date.now(); !existsSync(certs) && Date.now() - t < 30_000;) await new Promise((r) => setTimeout(r, 250));
    assert.ok(existsSync(certs), "the certificates file was not written");
    // the app's own page opened from the page (a message in a window of its own) is a window of the app: the desktop
    // bridge, the size asked for, a minimum size, and no update notice of its own
    const opened = app.waitForEvent("window");
    await win.evaluate(() => { window.open(`${location.origin}/`, "brevduva-test", "popup,width=700,height=600"); });
    const second = await opened;
    await second.waitForLoadState();
    assert.equal(await second.evaluate(() => typeof (window as any).ncmailDesktop?.native), "object");
    const sizes = await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().map((w) => ({ size: w.getSize(), min: w.getMinimumSize() })));
    assert.ok(sizes.some((w) => w.size[0] === 700 && w.size[1] === 600 && w.min[0] === 480 && w.min[1] === 360), JSON.stringify(sizes));
    await second.waitForTimeout(1500);
    assert.equal(await second.getByRole("region", { name: "Brevduva update" }).count(), 0);
    // the page's header shows Brevduva's name (NCMail 0.11.1 takes it from the desktop app)
    assert.equal((await win.evaluate(() => (window as any).ncmailDesktop.native)).appName, "Brevduva");
    // the menu bar (or tray) icon: there from the start, with what the page tells it; a window of its own cannot change it
    const said = () => readFileSync(join(logs, "desktop.log"), "utf8").split("\n").filter((l) => l.includes("menu bar:"));
    assert.ok(said().length >= 1, "the menu bar icon was not drawn");
    await second.evaluate(() => (window as any).ncmailDesktop.setMenuBar({ mail: [{ accountId: "x", name: "X", unread: 1 }], events: [] }));
    await win.evaluate(() => (window as any).ncmailDesktop.setMenuBar({ mail: [], events: [{ id: "e", title: "T", start: new Date(Date.now() + 6e5).toISOString(), end: new Date(Date.now() + 9e5).toISOString(), joinable: false }] }));
    for (let t = Date.now(); !said().some((l) => l.includes("1 meetings, 0 accounts")) && Date.now() - t < 10_000;) await new Promise((r) => setTimeout(r, 250));
    assert.ok(said().some((l) => l.includes("1 meetings, 0 accounts from the page")), said().join("\n"));
    assert.ok(!said().some((l) => l.includes("1 accounts")), "a window of its own changed the menu bar");
    ok = true;
  } finally {
    if (!ok) printLogs(logs);
    // an app stuck on an error dialog does not close by itself
    const proc = app.process();
    await Promise.race([app.close(), new Promise((r) => setTimeout(r, 20_000))]);
    if (proc.exitCode === null) proc.kill("SIGKILL");
    github.close();
  }
  assert.match(readFileSync(join(logs, "desktop.log"), "utf8"), /update check: latest is 99\.0\.0/);
  rmSync(root, { recursive: true, force: true, maxRetries: 5 });
});

test("the service names itself Brevduva to mail servers and web sites, not NCMail", () => {
  const service = readFileSync(join(import.meta.dirname, "..", "dist", "service", "server.mjs"), "utf8");
  assert.match(service, /clientInfo: \{ name: "Brevduva",/); // the IMAP ID command
  assert.match(service, /"support-url": "https:\/\/github\.com\/martindahlswe\/brevduva\/issues"/);
  assert.equal(service.match(/"user-agent": "Brevduva\/\d+\.\d+\.\d+"/g)?.length, 2); // calendars and contacts; one-click unsubscribe
  assert.match(service, /"user-agent": "Brevduva" \}/); // the Nextcloud login flow, which names the app password after it
  assert.match(service, /"-\/\/Brevduva\/\/Brevduva\/\/EN"/); // PRODID of the events it writes
  assert.match(service, /"PRODID:-\/\/Brevduva\/\/EN"/);
  assert.match(service, /\?\? "Brevduva"/); // Reporting-UA of read receipts
  assert.doesNotMatch(service, /name: "NCMail"|"user-agent": "(NCMail|Mail)"|\/\/NCMail\/\/|\?\? "NCMail"/);
});
