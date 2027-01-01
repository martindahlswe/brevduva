// The pages of Settings (ui/src/settingsPages.ts): the menu's sections and tabs, the line under Nextcloud, an account's
// letter, and the examples beside the date styles.
import { test } from "node:test";
import assert from "node:assert/strict";

(globalThis as any).localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
const { setLangOverride } = await import("../src/i18n.ts");
const s = await import("../src/settingsPages.ts");

test("every page and tab has a name and a blurb, each id once", () => {
  for (const list of [s.PREFS, s.TABS]) {
    assert.equal(new Set(list.map((p) => p.id)).size, list.length);
    for (const p of list) assert.ok(p.label && p.blurb.endsWith("."), p.id);
  }
  assert.equal(s.tabOf("labels").label, "Labels and saved searches");
  assert.equal(s.tabOf("gone" as any).id, "account");
});

test("one topic a page, and the old pages' ids still there (links to them open the page they meant)", () => {
  assert.deepEqual(s.PREFS.map((p) => p.id), ["reading", "writing", "notifications", "privacy", "look", "keyboard", "smart"]);
  assert.deepEqual(s.PREFS.map((p) => p.label.split("|")[0]), ["Reading", "Writing", "Notifications", "Privacy", "Appearance", "Keyboard", "Smart features"]);
  for (const id of ["notifications", "keyboard"] as const) assert.equal(s.sectionOf(id), "Preferences");
});

test("a page's section, and whether two pages are the same", () => {
  assert.equal(s.sectionOf("reading"), "Preferences");
  assert.equal(s.sectionOf("smart"), "Preferences");
  assert.equal(s.sectionOf("app"), "Preferences");
  assert.equal(s.sectionOf("nextcloud"), "Connections");
  assert.equal(s.sectionOf("dav"), "Connections");
  assert.equal(s.sectionOf("account"), "Accounts");
  assert.equal(s.sectionOf("add"), "Accounts");
  assert.ok(s.samePage({ kind: "account", id: "a", tab: "labels" }, { kind: "account", id: "a", tab: "labels" }));
  assert.ok(!s.samePage({ kind: "account", id: "a", tab: "labels" }, { kind: "account", id: "a", tab: "filters" }));
  assert.ok(!s.samePage({ kind: "reading" }, { kind: "writing" }));
});

test("the line under Nextcloud says how the connection is", () => {
  const conn = (valid: boolean | null) => ({ id: "x", label: "", baseUrl: "", host: "", user: "", email: "", main: true, valid });
  const nc = { available: true, connected: true, user: "eva", connections: [conn(true)] };
  assert.equal(s.ncSubtitle({ ...nc, available: false }), "Not set up");
  assert.equal(s.ncSubtitle({ ...nc, connected: false }), "Not connected");
  assert.equal(s.ncSubtitle({ ...nc, connections: [conn(true), conn(false)] }), "Needs reconnecting");
  assert.equal(s.ncSubtitle({ ...nc, connections: [conn(true), conn(null)] }), "2 connected");
  assert.equal(s.ncSubtitle(nc), "Connected as eva");
  assert.equal(s.ncSubtitle({ ...nc, connections: [] }), "Connected as eva");
});

test("an account's letter in the menu", () => {
  assert.equal(s.accountInitial({ name: " eva work", email: "eva@x.test" }), "E");
  assert.equal(s.accountInitial({ name: "", email: "åsa@x.test" }), "Å");
});

test("the date styles' examples: day first on a 24-hour clock, month first on a 12-hour clock; Swedish in Swedish", () => {
  const sample = new Date(2026, 11, 7, 14, 30);
  const sp = (x: string) => x.replace(/[\u2009\u202f\u00a0]/g, " ");
  setLangOverride("en");
  assert.equal(sp(s.dateStyleExample("24h", sample)), "7 December 2026 at 14:30");
  assert.equal(sp(s.dateStyleExample("12h", sample)), "December 7, 2026 at 2:30 PM");
  assert.equal(s.dateStyleExample("auto", sample), new Intl.DateTimeFormat([], { day: "numeric", month: "long", year: "numeric", hour: "numeric", minute: "2-digit" }).format(sample));
  setLangOverride("sv");
  assert.equal(sp(s.dateStyleExample("24h", sample)), "7 december 2026 kl. 14:30");
  assert.equal(sp(s.dateStyleExample("12h", sample)), "7 december 2026 kl. 2:30 em");
  setLangOverride(null);
});
