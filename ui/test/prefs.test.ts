// Settings kept in the window (ui/src/prefs.ts) and the language they pick (ui/src/i18n.ts): defaults, the keys older
// versions wrote, values that aren't valid, and being told when something changes.
import { test } from "node:test";
import assert from "node:assert/strict";

const store = new Map<string, string>();
(globalThis as any).localStorage = { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => { store.set(k, v); }, removeItem: (k: string) => { store.delete(k); } };
// a page: settings changed in another window arrive as "storage" events
const windowListeners: Record<string, () => void> = {};
(globalThis as any).window = { addEventListener: (type: string, fn: () => void) => { windowListeners[type] = fn; } };
const setSystemLanguage = (language: string | undefined) => Object.defineProperty(globalThis, "navigator", { value: { language }, configurable: true });

const { getPref, onPrefChange, setPref } = await import("../src/prefs.ts");
const { intlLocale, lang, onLangChange, serverText, setLangOverride, systemLang, t, tNode } = await import("../src/i18n.ts");

test("a setting not set yet has its default", () => {
  store.clear();
  assert.equal(getPref("listLayout"), "comfortable");
  assert.equal(getPref("undoSend"), 10);
  assert.equal(getPref("threads"), true);
  assert.equal(getPref("readReceipt"), false);
  assert.equal(getPref("shortcuts"), "");
  assert.equal(getPref("threadOrder"), "oldest"); // as before the setting: newest at the bottom
});

test("settings are read back as the type they have", () => {
  store.clear();
  setPref("readReceipt", true);
  assert.equal(store.get("ncmail.pref.readReceipt"), "1");
  assert.equal(getPref("readReceipt"), true);
  setPref("smartStarred", false);
  assert.equal(store.get("ncmail.pref.smartStarred"), "0");
  assert.equal(getPref("smartStarred"), false);
  store.set("ncmail.pref.smartUnread", "false");
  assert.equal(getPref("smartUnread"), false);
  store.set("ncmail.pref.smartUnread", "yes");
  assert.equal(getPref("smartUnread"), true);
  setPref("undoSend", 30);
  assert.equal(getPref("undoSend"), 30);
  store.set("ncmail.pref.undoSend", "soon");
  assert.equal(getPref("undoSend"), 10); // not a number: the default
  setPref("theme", "onyx");
  assert.equal(getPref("theme"), "onyx");
});

test("values a setting can't have are read as its default", () => {
  store.clear();
  for (const [k, bad, good] of [["listLayout", "grid", "table"], ["composeFormat", "markdown", "plain"], ["lang", "de", "sv"], ["threadOrder", "sideways", "newest"]] as const) {
    store.set(`ncmail.pref.${k}`, bad);
    assert.equal(getPref(k), k === "listLayout" ? "comfortable" : k === "composeFormat" ? "rich" : k === "threadOrder" ? "oldest" : "auto", k);
    store.set(`ncmail.pref.${k}`, good);
    assert.equal(getPref(k), good, k);
  }
});

test("the keys older versions wrote are still read, and written along", () => {
  store.clear();
  store.set("ncmail.threads", "0");
  assert.equal(getPref("threads"), false);
  store.set("ncmail.pref.threads", "1"); // the new key wins
  assert.equal(getPref("threads"), true);
  setPref("persist", false);
  assert.equal(store.get("ncmail.persist"), "0"); // the cache reads the old key at startup
  assert.equal(store.get("ncmail.pref.persist"), "0");
  // the old Compact density was the comfortable rows without sender pictures
  store.clear();
  assert.equal(getPref("listPictures"), true);
  store.set("ncmail.pref.density", "compact");
  assert.equal(getPref("listPictures"), false);
  setPref("listPictures", true);
  assert.equal(getPref("listPictures"), true);
});

test("listeners hear about changes here and in other windows until they stop", () => {
  let heard = 0;
  const stop = onPrefChange(() => { heard++; });
  setPref("readReceipt", true);
  windowListeners.storage!(); // another window changed one
  assert.equal(heard, 2);
  stop();
  setPref("readReceipt", false);
  assert.equal(heard, 2);
});

test("Automatic speaks the system's language: Swedish for any Swedish, otherwise English", () => {
  store.clear();
  setLangOverride(null);
  for (const [system, l] of [["sv-SE", "sv"], ["sv", "sv"], ["SV_fi", "sv"], ["en-US", "en"], ["nb-NO", "en"], ["svk", "en"], [undefined, "en"]] as const) {
    setSystemLanguage(system);
    assert.equal(systemLang(), l, String(system));
    assert.equal(lang(), l, String(system));
  }
  setSystemLanguage("en-GB");
  setPref("lang", "sv");
  assert.equal(lang(), "sv");
  assert.equal(intlLocale(), "sv-SE");
  assert.equal(t("Settings"), "Inställningar");
  setPref("lang", "en");
  setSystemLanguage("sv-SE");
  assert.equal(lang(), "en");
  assert.equal(intlLocale(), undefined);
  assert.equal(serverText("Folder not found"), "Folder not found");
  assert.equal(serverText(null), "");
  assert.equal(serverText(""), "");
});

test("language listeners are told the language now, and again only when it changes", () => {
  store.clear();
  setSystemLanguage("en-US");
  const heard: string[] = [];
  const stop = onLangChange((l) => heard.push(l));
  setPref("theme", "dark"); // not the language
  setPref("lang", "sv");
  setPref("lang", "sv");
  setPref("lang", "auto");
  stop();
  setPref("lang", "sv");
  assert.deepEqual(heard, ["en", "sv", "en"]);
  store.clear();
});

test("a text can have elements put in its places", () => {
  setLangOverride("en");
  const kbd = { type: "kbd", props: { children: "?" } };
  type El = { $$typeof: symbol; props: { children: unknown } };
  const out = tNode("Press {key} for help, {key} again or {other}", { key: kbd as any }) as unknown as El;
  assert.equal(typeof out.$$typeof, "symbol"); // a React element
  const parts = out.props.children as unknown[];
  assert.equal(parts.length, 5);
  assert.equal(parts[0], "Press ");
  assert.equal((parts[1] as El).props.children, kbd);
  assert.equal(parts[2], " for help, ");
  assert.equal(parts[4], " again or {other}"); // a place without an element stays as it is
  const plain = tNode("Nothing to fill", {}) as unknown as El;
  assert.equal(plain.props.children, "Nothing to fill");
  setLangOverride(null);
});
