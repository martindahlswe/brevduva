// The keyboard's one list of commands (ui/src/shortcuts.ts): writing keys down, reading them from key presses, what
// Settings keeps, and the clashes it shows.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  COMMANDS, CUSTOMIZABLE, allConflicts, comboFromEvent, combosFromEvent, lookupEvent, conflictsOf, effectiveMap, formatShortcut, hintOf, lookup, normalizeCombo, parseCustom, parseShortcut, withHint, worksInFields,
} from "../ui/src/shortcuts.ts";

test("keys are written one way: modifiers in order, letters lower case, Shift only where it says something", () => {
  assert.equal(normalizeCombo("e"), "e");
  assert.equal(normalizeCombo("I"), "Shift+i");
  assert.equal(normalizeCombo("shift+I"), "Shift+i");
  assert.equal(normalizeCombo("Shift+Ctrl+K"), "Mod+Shift+k");
  assert.equal(normalizeCombo("cmd+k"), "Mod+k");
  assert.equal(normalizeCombo("Shift+#"), "#"); // whatever a keyboard needs to type "#"
  assert.equal(normalizeCombo("Mod+Shift+7"), "Mod+Shift+7");
  assert.equal(normalizeCombo("esc"), "Escape");
  assert.equal(normalizeCombo("shift+down"), "Shift+ArrowDown");
  assert.equal(normalizeCombo("Mod++"), "Mod+Plus");
  assert.equal(normalizeCombo("f5"), "F5");
  assert.equal(normalizeCombo("Hyper+k"), null);
  assert.equal(normalizeCombo("Mod+"), null);
  assert.equal(normalizeCombo("Banana"), null);
});

test("a shortcut can be a sequence; anything that is not a key is refused", () => {
  assert.equal(parseShortcut("g  i"), "g i");
  assert.equal(parseShortcut("g Shift+I"), "g Shift+i");
  assert.equal(parseShortcut("g nope"), null);
  assert.equal(parseShortcut(""), null);
  assert.equal(parseShortcut("a b c d"), null);
});

test("a key press reads as the same key it is written as", () => {
  assert.equal(comboFromEvent({ key: "e" }), "e");
  assert.equal(comboFromEvent({ key: "I", shiftKey: true }), "Shift+i");
  assert.equal(comboFromEvent({ key: "#", shiftKey: true }), "#");
  assert.equal(comboFromEvent({ key: "?", shiftKey: true }), "?");
  assert.equal(comboFromEvent({ key: "k", metaKey: true }, true), "Mod+k");
  assert.equal(comboFromEvent({ key: "k", ctrlKey: true }, false), "Mod+k");
  assert.equal(comboFromEvent({ key: "K", ctrlKey: true, shiftKey: true }, false), "Mod+Shift+k");
  assert.equal(comboFromEvent({ key: "k", ctrlKey: true }, true), null); // a Mac's Ctrl K is the text field's
  assert.equal(comboFromEvent({ key: "e" }, true), "e");
  assert.equal(comboFromEvent({ key: "ArrowDown", shiftKey: true }), "Shift+ArrowDown");
  assert.equal(comboFromEvent({ key: " " }), "Space");
  assert.equal(comboFromEvent({ key: "Shift", shiftKey: true }), null);
  assert.equal(comboFromEvent({ key: "Dead" }), null);
  // every default is something a key press can give
  for (const d of COMMANDS) for (const k of [...d.keys, ...(d.native ?? [])]) assert.equal(parseShortcut(k), k, `${d.id}: ${k}`);
});

test("shortcuts are shown as the keyboard help writes them", () => {
  assert.equal(formatShortcut("Mod+k", true), "⌘ K");
  assert.equal(formatShortcut("Mod+k", false), "Ctrl K");
  assert.equal(formatShortcut("Shift+i", false), "Shift I");
  assert.equal(formatShortcut("g i", false), "g then i");
  assert.equal(formatShortcut("Escape", false), "Esc");
  assert.equal(formatShortcut("Shift+ArrowDown", false), "Shift ↓");
});

test("only Mod or Alt keys (and function keys) work while typing in a field", () => {
  assert.ok(worksInFields("Mod+k"));
  assert.ok(worksInFields("Alt+p"));
  assert.ok(worksInFields("F2"));
  assert.ok(!worksInFields("p"));
  assert.ok(!worksInFields("Shift+p"));
  assert.ok(!worksInFields("Escape"));
});

test("the defaults do not clash", () => {
  assert.deepEqual(allConflicts(effectiveMap()), []);
  // and every command has a distinct id
  assert.equal(new Set(COMMANDS.map((d) => d.id)).size, COMMANDS.length);
});

test("what Settings keeps is read safely: unknown commands, fixed ones and keys that are not keys are dropped", () => {
  assert.deepEqual(parseCustom(JSON.stringify({ archive: ["y", "nope nope nope nope"], send: ["Mod+j"], gone: ["x"], delete: [], star: "s" })), { archive: ["y"], delete: [] });
  assert.deepEqual(parseCustom("not json"), {});
  assert.deepEqual(parseCustom("[1]"), {});
  assert.deepEqual(parseCustom(""), {});
  const map = effectiveMap({ archive: ["y"], delete: [] });
  assert.deepEqual(map.archive, ["y"]);
  assert.deepEqual(map.delete, []);
  assert.deepEqual(map.reply, ["r", "Mod+r"]);
  assert.deepEqual(map.send, ["Mod+Enter"]); // the composer's keys stay
});

test("clashes: the same keys where both work, one sequence starting another, and keys the system takes", () => {
  // the same key in the list as Reply
  const same = conflictsOf("archive", effectiveMap({ archive: ["r"] }));
  assert.deepEqual(same.map((c) => [c.other, c.reason]), [["reply", "same"]]);
  // "g" alone would make every "g …" unreachable
  const prefix = conflictsOf("archive", effectiveMap({ archive: ["g"] }));
  assert.ok(prefix.length >= 6 && prefix.every((c) => c.reason === "prefix" && c.other.startsWith("go")));
  // an app-wide key clashes with Calendar's own, a list key does not (they are never on screen together)
  assert.deepEqual(conflictsOf("undo", effectiveMap({ undo: ["t"] })).map((c) => c.other), ["calToday"]);
  assert.deepEqual(conflictsOf("archive", effectiveMap({ archive: ["t"] })), []);
  // the composer's ⌘K (a link) is not the palette's: the composer keeps it
  assert.deepEqual(conflictsOf("palette", effectiveMap()), []);
  // the system's and the menu's
  assert.deepEqual(conflictsOf("archive", effectiveMap({ archive: ["Mod+c"] })).map((c) => c.reason), ["reserved"]);
  assert.deepEqual(conflictsOf("archive", effectiveMap({ archive: ["Mod+,"] })).map((c) => c.reason), ["reserved", "same"]);
  // ⌘R is Reply in Mail and Refresh in Calendar, Contacts and Tasks (never on screen together), not the reload it once was
  assert.deepEqual(conflictsOf("reply", effectiveMap()), []);
  assert.deepEqual(lookup(effectiveMap(), CUSTOMIZABLE.map((d) => d.id), ["Mod+r"]), { exact: ["reply"], prefix: false });
  assert.deepEqual(lookup(effectiveMap(), CUSTOMIZABLE.map((d) => d.id), ["Mod+Shift+r"]), { exact: ["replyAll"], prefix: false });
  // a pair is reported once
  assert.equal(allConflicts(effectiveMap({ archive: ["r"] })).length, 1);
});

test("a key pressed means a command, or the start of a sequence", () => {
  const map = effectiveMap();
  const ids = CUSTOMIZABLE.map((d) => d.id);
  assert.deepEqual(lookup(map, ids, ["e"]), { exact: ["archive"], prefix: false });
  assert.deepEqual(lookup(map, ids, ["g"]), { exact: [], prefix: true });
  assert.deepEqual(lookup(map, ids, ["g", "a"]), { exact: ["goArchive"], prefix: false });
  assert.deepEqual(lookup(map, ids, ["Mod+k"]), { exact: ["palette"], prefix: false });
  // only among the commands that can run here
  assert.deepEqual(lookup(map, ["reply"], ["e"]), { exact: [], prefix: false });
  // changed keys count, the old ones no longer do
  const custom = effectiveMap({ archive: ["y"] });
  assert.deepEqual(lookup(custom, ids, ["y"]).exact, ["archive"]);
  assert.deepEqual(lookup(custom, ids, ["e"]).exact, []);
});

test("[ and ] work where they are typed with Option (Mac) or AltGr (Windows), as on Nordic and German keyboards", () => {
  // a Mac: ⌥8 is "["
  assert.deepEqual(combosFromEvent({ key: "[", altKey: true }, true), ["Alt+[", "["]);
  // Windows: AltGr is Ctrl+Alt
  assert.deepEqual(combosFromEvent({ key: "]", altKey: true, ctrlKey: true }, false), ["Mod+Alt+]", "]"]);
  // a US keyboard: just the key
  assert.deepEqual(combosFromEvent({ key: "[" }, true), ["["]);
  // letters, ⌘ and Alt alone on Windows keep their meaning
  assert.deepEqual(combosFromEvent({ key: "p", altKey: true }, true), ["Alt+p"]);
  assert.deepEqual(combosFromEvent({ key: "[", metaKey: true, altKey: true }, true), ["Mod+Alt+["]);
  assert.deepEqual(combosFromEvent({ key: "[", altKey: true }, false), ["Alt+["]);
  assert.deepEqual(combosFromEvent({ key: "Shift" }, true), []);
  // the first reading that means something wins: "[" is the previous tab, unless Alt+[ itself was given a command
  const map = effectiveMap();
  const ids = CUSTOMIZABLE.map((d) => d.id);
  assert.deepEqual(lookupEvent(map, ids, [], ["Alt+[", "["]), { combo: "[", exact: ["prevTab"], prefix: false });
  const custom = effectiveMap({ archive: ["Alt+["] });
  assert.equal(lookupEvent(custom, ids, [], ["Alt+[", "["])!.combo, "Alt+[");
  // nothing: the key as pressed
  assert.deepEqual(lookupEvent(map, ids, [], ["Alt+§", "§"]), { combo: "Alt+§", exact: [], prefix: false });
});

test("hints show the keys as they are now: a changed shortcut, a removed one, the menu's own", () => {
  const defaults = effectiveMap();
  assert.equal(hintOf("archive", defaults, false), "e");
  assert.equal(hintOf("read", defaults, false), "Shift I");
  assert.equal(hintOf("goInbox", defaults, false), "g then i");
  const changed = effectiveMap(parseCustom(JSON.stringify({ archive: ["Mod+Shift+a"], reply: [], delete: ["d", "Delete"] })));
  assert.equal(hintOf("archive", changed, true), "⌘ Shift A");
  assert.equal(hintOf("archive", changed, false), "Ctrl Shift A");
  assert.equal(hintOf("reply", changed, false), ""); // no key any more: no hint
  assert.equal(hintOf("delete", changed, false), "d"); // the first of its keys
  assert.equal(hintOf("goSettings", changed, true), "⌘ ,"); // only the desktop menu's key
  assert.equal(hintOf("bold", changed, true), "⌘ B"); // fixed: always its own
  assert.equal(hintOf("nope", changed, true), "");
  assert.equal(withHint("Archive", hintOf("archive", changed, false)), "Archive (Ctrl Shift A)");
  assert.equal(withHint("Reply", hintOf("reply", changed, false)), "Reply");
});
