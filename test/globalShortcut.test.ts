// The desktop app's system-wide New Message shortcut (ui/src/globalShortcut.ts): read from key presses by their place on
// the keyboard, written as the core keeps it, shown as each system writes it, and compared with the app's own shortcuts.
import { test } from "node:test";
import assert from "node:assert/strict";
import { QUICK_DEFAULT, globalFromEvent, globalKeys, inAppForm, parseGlobal } from "../ui/src/globalShortcut.ts";

test("a press is the key's place on the keyboard with its modifiers, in one order", () => {
  assert.deepEqual(globalFromEvent({ code: "KeyN", ctrlKey: true, altKey: true }), { combo: QUICK_DEFAULT });
  // ⌥N on a Mac types "˜": the code is still KeyN
  assert.deepEqual(globalFromEvent({ code: "KeyN", metaKey: true, shiftKey: true, altKey: true }), { combo: "Alt+Shift+Super+KeyN" });
  assert.deepEqual(globalFromEvent({ code: "F5", ctrlKey: true }), { combo: "Ctrl+F5" });
  assert.deepEqual(globalFromEvent({ code: "Digit1", altKey: true }), { combo: "Alt+Digit1" });
});

test("while recording: a modifier alone waits, a key needs Ctrl, Alt or Super, unknown keys are refused", () => {
  assert.deepEqual(globalFromEvent({ code: "ControlLeft", ctrlKey: true }), { wait: "modifier" });
  assert.deepEqual(globalFromEvent({ code: "MetaRight", metaKey: true }), { wait: "modifier" });
  assert.deepEqual(globalFromEvent({ code: "KeyN" }), { wait: "needs-modifier" });
  assert.deepEqual(globalFromEvent({ code: "KeyN", shiftKey: true }), { wait: "needs-modifier" });
  assert.deepEqual(globalFromEvent({ code: "AudioVolumeUp", ctrlKey: true }), { wait: "unknown" });
  assert.deepEqual(globalFromEvent({ code: "IntlBackslash", ctrlKey: true }), { wait: "unknown" });
});

test("written one way, as the core reads it", () => {
  assert.equal(parseGlobal("Ctrl+Alt+KeyN"), "Ctrl+Alt+KeyN");
  assert.equal(parseGlobal("alt+control+KeyN"), "Ctrl+Alt+KeyN");
  assert.equal(parseGlobal("Shift+Cmd+F24"), "Shift+Super+F24");
  assert.equal(parseGlobal("Shift+KeyN"), null);
  assert.equal(parseGlobal("Ctrl+Ctrl+KeyN"), null);
  assert.equal(parseGlobal("Ctrl+N"), null);
  assert.equal(parseGlobal("Ctrl+F25"), null);
  assert.equal(parseGlobal(""), null);
});

test("shown as each system writes it", () => {
  assert.deepEqual(globalKeys(QUICK_DEFAULT, "darwin"), ["⌃", "⌥", "N"]);
  assert.deepEqual(globalKeys(QUICK_DEFAULT, "win32"), ["Ctrl", "Alt", "N"]);
  assert.deepEqual(globalKeys("Shift+Super+Digit1", "win32"), ["Shift", "Win", "1"]);
  assert.deepEqual(globalKeys("Shift+Super+Digit1", "linux"), ["Shift", "Super", "1"]);
  assert.deepEqual(globalKeys("Super+ArrowUp", "darwin"), ["⌘", "↑"]);
  assert.deepEqual(globalKeys("Ctrl+Numpad4", "linux"), ["Ctrl", "Num 4"]);
});

test("the same keys as the app's own shortcuts write them, to find a clash", () => {
  assert.equal(inAppForm("Ctrl+Alt+KeyN", false), "Mod+Alt+n");
  assert.equal(inAppForm("Ctrl+Alt+KeyN", true), null); // the app's shortcuts never use Ctrl on a Mac
  assert.equal(inAppForm("Super+KeyN", true), "Mod+n");
  assert.equal(inAppForm("Super+KeyN", false), null);
  assert.equal(inAppForm("Alt+Shift+ArrowUp", false), "Alt+Shift+ArrowUp");
  assert.equal(inAppForm("Ctrl+Backquote", false), null);
});
