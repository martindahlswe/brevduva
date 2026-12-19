// What an older version kept of the Nextcloud instance's theme (ui/src/theme.ts) is dropped at start-up without errors,
// and the colour theme chosen in Settings is left as it was.
import { test } from "node:test";
import assert from "node:assert/strict";
import { forgetNextcloudTheme } from "../ui/src/theme.ts";

function fakeStorage(entries: Record<string, string>) {
  const map = new Map(Object.entries(entries));
  return {
    map,
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => void map.set(k, v),
    removeItem: (k: string) => void map.delete(k),
  };
}

test("an old stored Nextcloud theme is removed; the chosen colour theme stays", () => {
  const s = fakeStorage({
    "ncmail.theme": JSON.stringify({ enabled: true, name: "Cloud", cssUrl: "https://cloud.example/theme.css" }),
    "ncmail.dark": "1",
    "ncmail.pref.theme": "indigo",
  });
  forgetNextcloudTheme(s);
  assert.deepEqual([...s.map], [["ncmail.pref.theme", "indigo"]]);
});

test("a malformed old value causes no error and changes nothing else", () => {
  const s = fakeStorage({ "ncmail.theme": "{not json", "ncmail.pref.theme": "auto", "ncmail.pref.lang": "sv" });
  assert.doesNotThrow(() => forgetNextcloudTheme(s));
  assert.deepEqual(Object.fromEntries(s.map), { "ncmail.pref.theme": "auto", "ncmail.pref.lang": "sv" });
});

test("nothing stored, or storage that refuses, is fine", () => {
  const empty = fakeStorage({});
  forgetNextcloudTheme(empty);
  assert.equal(empty.map.size, 0);
  assert.doesNotThrow(() => forgetNextcloudTheme({ removeItem: () => { throw new Error("denied"); } }));
});
