// Searching Settings (ui/src/settingsSearch.ts): every card of every page has an entry, words are found in English and
// Swedish, with or without accents, by the start of a word, the title counting most, and an account's cards only when
// there is an account.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";

const store = new Map<string, string>();
(globalThis as any).localStorage = { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => { store.set(k, v); }, removeItem: (k: string) => { store.delete(k); } };
const { setLangOverride } = await import("../src/i18n.ts");
const s = await import("../src/settingsSearch.ts");

const where = (e: { at: { kind: string; tab?: string } }) => (e.at.kind === "account" ? `account:${e.at.tab}` : e.at.kind);
const cards = (q: string, o?: { accounts?: boolean }) => s.searchSettings(q, o).map((e) => e.card);

test("every card the settings pages show has a search entry (a new card without one fails here)", () => {
  // the titles of the cards, as the settings screens write them: <h3>{t("…")}</h3>, a FoldCard's title, a server card's
  const dir = new URL("../src/", import.meta.url);
  const files = ["Settings.tsx", "AccountForm.tsx", ...readdirSync(dir).filter((f) => /Settings\.tsx$|^(IdentityEditor|Subscriptions)\.tsx$/.test(f))];
  const known = new Set(s.SEARCH.map((e) => e.card));
  // titles that aren't settings of their own: a sign-in step, a list's subheading, empty states, a Nextcloud's own name
  const not = new Set(["Your account", "Add another Nextcloud", "Other servers", "Servers", "Filters are not available", "Add another sender address", "Add a key or certificate"]);
  const missing: string[] = [];
  for (const f of new Set(files)) {
    const src = readFileSync(new URL(f, dir), "utf8");
    const titles = [...src.matchAll(/<h3[^>]*>\s*\{t\("([^"]+)"\)\}/g), ...src.matchAll(/(?:FoldCard|ServerFields) title=\{t\("([^"]+)"\)\}/g)].map((m) => m[1]!);
    for (const title of titles) if (!known.has(title) && !not.has(title)) missing.push(`${f}: ${title}`);
  }
  assert.deepEqual(missing, []);
});

test("every page has at least one entry, and no entry points at a page that isn't there", () => {
  const pages = new Set(s.SEARCH.map(where));
  assert.deepEqual([...s.SEARCH_PAGES].filter((p) => !pages.has(p)), []);
  assert.deepEqual([...pages].filter((p) => !s.SEARCH_PAGES.includes(p)), []);
});

test("found by title, by other words, and by the start of a word; the title counts most", () => {
  setLangOverride("en");
  assert.equal(cards("quiet")[0], "Quiet hours");
  assert.equal(cards("do not disturb")[0], "Quiet hours");
  assert.equal(cards("dark")[0], "Theme");
  assert.equal(cards("imap")[0], "Incoming mail (IMAP)");
  assert.equal(cards("vacat")[0], "Out of office");
  assert.equal(cards("dkim")[0], "Mail server name");
  // "signatures" is a card's title; another card only mentions it
  assert.deepEqual(cards("signature").slice(0, 1), ["Signatures"]);
  assert.ok(cards("signature").includes("Sender addresses"));
  // every word must match
  assert.deepEqual(cards("quiet imap"), []);
  assert.deepEqual(cards("   "), []);
  assert.deepEqual(cards("zzzz"), []);
  setLangOverride(null);
});

test("in Swedish: Swedish words, without accents too, and the English ones still work", () => {
  setLangOverride("sv");
  assert.equal(cards("semester")[0], "Out of office");
  assert.equal(cards("mörkt")[0], "Theme");
  assert.equal(cards("morkt")[0], "Theme");
  assert.equal(cards("tysta")[0], "Quiet hours");
  assert.equal(cards("vacation")[0], "Out of office");
  setLangOverride(null);
});

test("an account's cards only when there is an account", () => {
  setLangOverride("en");
  assert.ok(cards("imap").length > 0);
  assert.deepEqual(cards("imap", { accounts: false }), []);
  assert.equal(cards("quiet", { accounts: false })[0], "Quiet hours");
  setLangOverride(null);
});

test("each result says which page it is on", () => {
  setLangOverride("en");
  const e = s.searchSettings("quiet")[0]!;
  assert.equal(s.placeLabel(e.at), "Notifications");
  assert.equal(s.placeLabel(s.searchSettings("imap")[0]!.at), "Account and servers");
  assert.equal(s.placeLabel(s.searchSettings("caldav")[0]!.at), "Calendars and contacts");
  setLangOverride(null);
});

test("what only phones have in Settings is found only there", () => {
  setLangOverride("en");
  assert.deepEqual(cards("logs"), []);
  assert.deepEqual(s.searchSettings("logs", { app: true }).map((e) => e.card), ["Troubleshooting"]);
  assert.equal(s.searchSettings("quit", { app: true })[0]!.card, "Quit Brevduva");
  assert.equal(s.searchSettings("licences", { app: true })[0]!.card, "About Brevduva");
  assert.equal(s.placeLabel({ kind: "app" }), "App and updates");
  setLangOverride(null);
});
