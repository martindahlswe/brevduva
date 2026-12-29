// The keyboard's one list of commands (ui/src/shortcuts.ts): writing keys down, reading them from key presses, what
// Settings keeps, and the clashes it shows.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  COMMAND, COMMANDS, CUSTOMIZABLE, RESERVED, allConflicts, defaultKeys, comboFromEvent, combosFromEvent, lookupEvent, conflictsOf, effectiveMap, formatShortcut, hintOf, lookup, normalizeCombo, parseCustom, parseShortcut, withHint, worksInFields,
} from "../src/shortcuts.ts";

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
  for (const d of COMMANDS) for (const k of [...d.keys, ...(d.mac ?? []), ...(d.native ?? [])]) assert.equal(parseShortcut(k), k, `${d.id}: ${k}`);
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

test("the defaults do not clash, on a Mac or elsewhere", () => {
  assert.deepEqual(allConflicts(effectiveMap({}, true)), []);
  assert.deepEqual(allConflicts(effectiveMap({}, false)), []);
  // nor do the views' own keys (Calendar's, Contacts', Tasks', the composer's) with anything where they work
  for (const mac of [true, false]) for (const d of COMMANDS) assert.deepEqual(conflictsOf(d.id, effectiveMap({}, mac)), [], `${d.id} (mac: ${mac})`);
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
  // a Mac's own keys are defaults there, and only there
  assert.deepEqual(effectiveMap({}, true).archive, ["e", "Mod+Ctrl+a"]);
  assert.deepEqual(effectiveMap({}, false).archive, ["e"]);
  assert.deepEqual(defaultKeys(COMMAND.get("refresh")!, true), ["F5", "Mod+Shift+n"]);
  assert.deepEqual(defaultKeys(COMMAND.get("refresh")!, false), ["F5"]);
  assert.deepEqual(effectiveMap({ send: ["Mod+j"] }, false).send, ["Mod+Enter"]); // the composer's keys stay
  assert.deepEqual(effectiveMap({ send: ["Mod+j"] }, true).send, ["Mod+Enter", "Mod+Shift+d"]); // with Apple Mail's ⇧⌘D on a Mac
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
  // Calendar's g (a date) and the "g i" sequences are never pressed in the same place: those are not in Calendar
  assert.deepEqual(conflictsOf("goInbox", effectiveMap()), []);
  assert.deepEqual(conflictsOf("goInbox", effectiveMap({ goInbox: ["t"] })), []); // (t is Calendar's Today)
  assert.deepEqual(conflictsOf("undo", effectiveMap({ undo: ["g"] })).map((c) => c.other).filter((o) => o === "calGoTo"), ["calGoTo"]);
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

test("the keys of Apple Mail and Outlook beside Gmail's: what each means, here and on a Mac", () => {
  const ids = CUSTOMIZABLE.map((d) => d.id);
  for (const mac of [true, false]) {
    const map = effectiveMap({}, mac);
    const is = (keys: string, id: string) => assert.deepEqual(lookup(map, ids, keys.split(" ")), { exact: [id], prefix: false }, `${keys} (mac: ${mac})`);
    is("Mod+Shift+f", "forward");
    is("Mod+Backspace", "delete");
    is("Backspace", "delete");
    is("Shift+Backspace", "deleteForever");
    is("Shift+Delete", "deleteForever");
    is("Mod+Shift+u", "toggleRead");
    is("Mod+Shift+l", "star");
    is("Mod+Shift+j", "spam");
    is("Mod+o", "openWindow");
    is("Mod+f", "search");
    is("Mod+z", "undo");
    is("F5", "refresh");
    // the single keys: l labels, Shift L replies to the list, u and Shift U mark unread
    is("l", "label");
    is("Shift+l", "replyList");
    is("u", "unread");
    is("Shift+u", "unread");
    is("[", "prevTab");
    is("]", "nextTab");
    // Calendar's, Contacts' and Tasks' own
    const views = COMMANDS.filter((d) => d.fixed).map((d) => d.id);
    const own = (keys: string, id: string) => assert.ok(lookup(map, views, [keys]).exact.includes(id), `${keys} → ${id}`);
    own("Mod+t", "calToday"); own("g", "calGoTo"); own("Enter", "calOpen"); own("Mod+f", "calSearch"); own("F5", "calRefresh");
    own("j", "conNext"); own("k", "conNext"); own("#", "conDelete"); own("Delete", "conDelete"); own("Mod+f", "conSearch");
    own("j", "taskNext"); own("ArrowUp", "taskNext"); own("Enter", "taskOpen"); own("e", "taskOpen"); own("Space", "taskDone"); own("x", "taskDone"); own("#", "taskDelete"); own("Delete", "taskDelete");
  }
  // only a Mac's: ⌃⌘A archives, ⇧⌘N gets new mail, ⇧⌘D sends
  const mac = effectiveMap({}, true), other = effectiveMap({}, false);
  assert.deepEqual(lookup(mac, ids, ["Mod+Ctrl+a"]).exact, ["archive"]);
  assert.deepEqual(lookup(mac, ids, ["Mod+Shift+n"]).exact, ["refresh"]);
  assert.deepEqual(lookup(other, ids, ["Mod+Shift+n"]).exact, []);
  assert.deepEqual(lookup(mac, ["send"], ["Mod+Shift+d"]).exact, ["send"]);
  assert.deepEqual(lookup(other, ["send"], ["Mod+Shift+d"]).exact, []);
  // the menu's: ⌘N is new (a message, an event…), ⌘/ the list of shortcuts; ⌘Z and ⌘F are the app's, no longer the page's
  assert.deepEqual(COMMAND.get("help")!.native, ["Mod+/"]);
  for (const id of ["compose", "calNew", "conNew", "taskNew"]) assert.deepEqual(COMMAND.get(id)!.native, ["Mod+n"], id);
  assert.equal(RESERVED["Mod+n"], "Write a new message");
  assert.equal(RESERVED["Mod+z"], undefined);
  assert.equal(RESERVED["Mod+f"], undefined);
});

test("⌃ beside ⌘ on a Mac: written, read from a key press and shown", () => {
  assert.equal(normalizeCombo("Ctrl+Cmd+a"), "Mod+Ctrl+a");
  assert.equal(normalizeCombo("⌃+⌘+a"), "Mod+Ctrl+a");
  assert.equal(normalizeCombo("Ctrl+Alt+a"), "Mod+Alt+a"); // no ⌘: Ctrl is Mod
  assert.equal(normalizeCombo("Ctrl+a"), "Mod+a"); // Ctrl alone is Mod (Ctrl elsewhere, ⌘ on a Mac)
  assert.equal(comboFromEvent({ key: "a", metaKey: true, ctrlKey: true }, true), "Mod+Ctrl+a");
  assert.equal(comboFromEvent({ key: "a", ctrlKey: true }, true), null); // a text field's own
  assert.equal(comboFromEvent({ key: "a", ctrlKey: true }, false), "Mod+a");
  assert.equal(formatShortcut("Mod+Ctrl+a", true), "⌃ ⌘ A");
  assert.equal(formatShortcut("Mod+Shift+Backspace", true), "⌘ Shift Backspace");
  assert.ok(worksInFields("Mod+Ctrl+a"));
});
