/**
 * Every command the keyboard, the command palette (⌘K) and the shortcut list (?) know, with its default shortcut: one list,
 * so the three cannot drift apart. Pure (no React, no page), so it is tested on its own (ui/test/shortcuts.test.ts); what the
 * commands do lives with the views that can do them (commands.ts, MailView, App).
 *
 * A shortcut is written as its keys, a sequence separated by spaces ("g i": g, then i). One key is its modifiers and the key
 * joined by "+", modifiers in the order Mod, Alt, Shift: "e", "Shift+i", "Mod+k", "Shift+ArrowDown", "#". Mod is ⌘ on a Mac
 * and Ctrl elsewhere. Letters are lower case (Shift says it is a capital); other characters are as typed, without Shift
 * (which keyboard needs Shift for "#" or "?" differs), and named keys keep the browser's name ("Enter", "Delete", "ArrowUp").
 * Ctrl is the Control key on a Mac, next to ⌘ ("Mod+Ctrl+a" is ⌃⌘A); elsewhere Control is Mod, so it is only in a Mac's keys.
 */

import { N_, t } from "./i18n.ts";

/** Where a command's keys work: everywhere in the main window, or only in one view (or the composer). */
export type Scope = "app" | "mail" | "calendar" | "contacts" | "tasks" | "composer";

export interface CommandDef {
  id: string;
  /** What it does, as the palette and the list of shortcuts say it. */
  label: string;
  /** The heading it is listed under in the list of shortcuts and in Settings. */
  group: string;
  scope: Scope;
  /** The default shortcuts (none: only in the palette, until one is given in Settings). */
  keys: string[];
  /** More default shortcuts on a Mac only (as Apple Mail has them: ⌃⌘A archives, ⇧⌘N gets new mail). */
  mac?: string[];
  /** Views where its keys do not work though its scope says so ("g i" is not in Calendar, where g goes to a date). */
  notIn?: Scope[];
  /** Handled by its own view or the editor, not changed in Settings (listed for the help and for conflicts). */
  fixed?: boolean;
  /** Shortcuts the desktop app's own menu handles (shown, never handled by the page; taken for conflicts). */
  native?: string[];
  /** Other words it is found by in the palette. */
  words?: string;
  icon?: string;
  /** Not offered in the palette (keys that only make sense as keys, like next message). */
  noPalette?: boolean;
  /** Works while typing in a field (only with Mod or Alt, so typing itself never sets it off). */
  inFields?: boolean;
}

const c = (id: string, label: string, group: string, scope: Scope, keys: string[], more: Partial<CommandDef> = {}): CommandDef => ({ id, label, group, scope, keys, ...more });
const MOVE = N_("Move around"), ACT = N_("Act on messages"), GO = N_("Go to"), VIEW = N_("Views and windows"), WRITE = N_("Writing");

export const COMMANDS: CommandDef[] = [
  c("palette", N_("Open the command palette"), VIEW, "app", ["Mod+k"], { inFields: true, noPalette: true, icon: "search" }),
  c("help", N_("Keyboard shortcuts"), VIEW, "app", ["?"], { native: ["Mod+/"], icon: "help", words: "help keys list" }),
  c("search", N_("Search mail"), MOVE, "mail", ["/", "Mod+f"], { inFields: true, icon: "search", words: "find" }),
  c("next", N_("Next message"), MOVE, "mail", ["j", "ArrowDown"], { noPalette: true }),
  c("prev", N_("Previous message"), MOVE, "mail", ["k", "ArrowUp"], { noPalette: true }),
  c("open", N_("Open the message"), MOVE, "mail", ["Enter"], { noPalette: true }),
  c("openWindow", N_("Open the message in a new window"), MOVE, "mail", ["Mod+o"], { icon: "popOut", words: "pop out window" }),
  c("close", N_("Close the message, clear the selection or search"), MOVE, "mail", ["Escape"], { noPalette: true }),
  c("prevTab", N_("Previous Inbox tab (split inbox)"), MOVE, "mail", ["["], { words: "important newsletters notifications screener" }),
  c("nextTab", N_("Next Inbox tab (split inbox)"), MOVE, "mail", ["]"], { words: "important newsletters notifications screener" }),
  // (not in Calendar, where g goes to a date)
  c("goInbox", N_("Go to Inbox"), GO, "app", ["g i"], { icon: "inbox", notIn: ["calendar"] }),
  c("goSent", N_("Go to Sent"), GO, "app", ["g s"], { icon: "send", notIn: ["calendar"] }),
  c("goDrafts", N_("Go to Drafts"), GO, "app", ["g d"], { icon: "draft", notIn: ["calendar"] }),
  c("goArchive", N_("Go to Archive"), GO, "app", ["g a"], { icon: "archive", notIn: ["calendar"] }),
  c("goTrash", N_("Go to Trash"), GO, "app", ["g t"], { icon: "trash", notIn: ["calendar"] }),
  c("goJunk", N_("Go to Junk"), GO, "app", ["g j"], { icon: "spam", words: "spam", notIn: ["calendar"] }),
  c("goMail", N_("Go to Mail"), GO, "app", [], { native: ["Mod+1"], icon: "mail" }),
  c("goCalendar", N_("Go to Calendar"), GO, "app", [], { native: ["Mod+2"], icon: "calendar", words: "events" }),
  c("goContacts", N_("Go to Contacts"), GO, "app", [], { native: ["Mod+3"], icon: "users", words: "people address book" }),
  c("goTasks", N_("Go to Tasks"), GO, "app", [], { native: ["Mod+4"], icon: "check", words: "todo to-do nextcloud tasks lists" }),
  c("goSettings", N_("Open Settings"), GO, "app", [], { native: ["Mod+,"], icon: "settings", words: "preferences options" }),
  // the keys of Gmail (single letters) beside those of Apple Mail and Outlook (with ⌘ or Ctrl)
  c("compose", N_("Write a new message"), ACT, "mail", ["c"], { native: ["Mod+n"], icon: "compose", words: "new message compose" }),
  c("reply", N_("Reply"), ACT, "mail", ["r", "Mod+r"], { icon: "reply" }),
  c("replyAll", N_("Reply all"), ACT, "mail", ["a", "Mod+Shift+r"], { icon: "replyAll" }),
  c("replyList", N_("Reply to the mailing list"), ACT, "mail", ["Shift+l"], { icon: "thread" }),
  c("forward", N_("Forward"), ACT, "mail", ["f", "Mod+Shift+f"], { icon: "forward" }),
  c("archive", N_("Archive"), ACT, "mail", ["e"], { mac: ["Mod+Ctrl+a"], icon: "archive" }),
  c("delete", N_("Delete"), ACT, "mail", ["#", "Delete", "Backspace", "Mod+Backspace"], { icon: "trash", words: "trash remove" }),
  c("deleteForever", N_("Delete forever…"), ACT, "mail", ["Shift+Delete", "Shift+Backspace"], { icon: "trash", words: "trash remove permanently" }),
  c("spam", N_("Report spam"), ACT, "mail", ["!", "Mod+Shift+j"], { icon: "spam", words: "junk not spam" }),
  c("read", N_("Mark as read"), ACT, "mail", ["Shift+i"], { icon: "mailOpen", words: "seen" }),
  c("unread", N_("Mark as unread"), ACT, "mail", ["u", "Shift+u"], { icon: "mail", words: "unseen" }),
  c("toggleRead", N_("Mark as read or unread"), ACT, "mail", ["Mod+Shift+u"], { noPalette: true }),
  c("star", N_("Star or unstar"), ACT, "mail", ["s", "Mod+Shift+l"], { icon: "star", words: "flag" }),
  c("snooze", N_("Snooze…"), ACT, "mail", ["b"], { icon: "clock", words: "later remind" }),
  c("mute", N_("Mute or unmute the conversation"), ACT, "mail", ["m"], { icon: "bellOff", words: "ignore silence" }),
  c("move", N_("Move to…"), ACT, "mail", ["v"], { icon: "move", words: "folder file" }),
  c("copy", N_("Copy to…"), ACT, "mail", [], { icon: "copy", words: "folder" }),
  c("label", N_("Label…"), ACT, "mail", ["l"], { icon: "tag", words: "tag" }),
  c("select", N_("Select or deselect"), ACT, "mail", ["x"], { noPalette: true }),
  c("extendDown", N_("Extend the selection down"), ACT, "mail", ["Shift+ArrowDown"], { noPalette: true }),
  c("extendUp", N_("Extend the selection up"), ACT, "mail", ["Shift+ArrowUp"], { noPalette: true }),
  c("selectAll", N_("Select all loaded"), ACT, "mail", ["Mod+a"], { icon: "check" }),
  c("undo", N_("Undo the last action"), ACT, "app", ["z", "Mod+z"], { icon: "undo" }),
  c("refresh", N_("Refresh the folder"), VIEW, "mail", ["F5"], { mac: ["Mod+Shift+n"], icon: "refresh", words: "reload sync check mail get new" }),
  c("readingPane", N_("Turn the reading pane on or off"), VIEW, "app", [], { icon: "rows", words: "preview layout" }),
  c("threads", N_("Group into conversations on or off"), VIEW, "mail", [], { icon: "thread", words: "threads" }),
  c("saveSearch", N_("Save this search…"), VIEW, "mail", [], { icon: "plus" }),
  c("source", N_("View source and headers"), VIEW, "mail", [], { icon: "info", words: "raw headers" }),
  c("makeFilter", N_("Make a filter from this message…"), ACT, "mail", [], { icon: "filter", words: "rule sieve sort automatically" }),
  // the smart features (SmartPanel.tsx, SmartSearch.tsx): offered only while they are on, with a model ready
  c("summarize", N_("Summarize the conversation"), ACT, "mail", [], { icon: "list", words: "smart summary tldr model" }),
  c("whatToDo", N_("What do I need to do?"), ACT, "mail", [], { icon: "check", words: "smart tasks todo action items model" }),
  c("askSearch", N_("Ask in plain words…"), MOVE, "mail", [], { icon: "search", words: "smart search question natural language model" }),
  // the composer's own keys (the editor handles them; ⌘K there inserts a link, the palette stays out of it)
  c("send", N_("Send"), WRITE, "composer", ["Mod+Enter"], { mac: ["Mod+Shift+d"], fixed: true, noPalette: true }),
  c("saveDraft", N_("Save the draft"), WRITE, "composer", ["Mod+s"], { fixed: true, noPalette: true }),
  c("bold", N_("Bold"), WRITE, "composer", ["Mod+b"], { fixed: true, noPalette: true }),
  c("italic", N_("Italic"), WRITE, "composer", ["Mod+i"], { fixed: true, noPalette: true }),
  c("underline", N_("Underline"), WRITE, "composer", ["Mod+u"], { fixed: true, noPalette: true }),
  c("link", N_("Insert a link"), WRITE, "composer", ["Mod+k"], { fixed: true, noPalette: true }),
  c("numbered", N_("Numbered list"), WRITE, "composer", ["Mod+Shift+7"], { fixed: true, noPalette: true }),
  c("bullets", N_("Bulleted list"), WRITE, "composer", ["Mod+Shift+8"], { fixed: true, noPalette: true }),
  c("quote", N_("Quote"), WRITE, "composer", ["Mod+Shift+b"], { fixed: true, noPalette: true }),
  c("editorUndo", N_("Undo"), WRITE, "composer", ["Mod+z"], { fixed: true, noPalette: true }),
  c("composeClose", N_("Close (asks whether to save the draft)"), WRITE, "composer", ["Escape"], { fixed: true, noPalette: true }),
  // Calendar's, Contacts' and Tasks' own keys (handled there); ⌘N is the app menu's New Event, New Contact, New Task
  c("calToday", N_("Today"), N_("Calendar"), "calendar", ["t", "Mod+t"], { fixed: true, noPalette: true }),
  c("calGoTo", N_("Go to a date…"), N_("Calendar"), "calendar", ["g"], { fixed: true, noPalette: true }),
  c("calNext", N_("Next period"), N_("Calendar"), "calendar", ["j", "ArrowRight"], { fixed: true, noPalette: true }),
  c("calPrev", N_("Previous period"), N_("Calendar"), "calendar", ["k", "ArrowLeft"], { fixed: true, noPalette: true }),
  c("calDay", N_("Day"), N_("Calendar"), "calendar", ["d"], { fixed: true, noPalette: true }),
  c("calWeek", N_("Week"), N_("Calendar"), "calendar", ["w"], { fixed: true, noPalette: true }),
  c("calMonth", N_("Month"), N_("Calendar"), "calendar", ["m"], { fixed: true, noPalette: true }),
  c("calYear", N_("Year"), N_("Calendar"), "calendar", ["y"], { fixed: true, noPalette: true }),
  c("calAgenda", N_("Agenda"), N_("Calendar"), "calendar", ["a"], { fixed: true, noPalette: true }),
  c("calNew", N_("New event"), N_("Calendar"), "calendar", ["c"], { native: ["Mod+n"], fixed: true, noPalette: true }),
  c("calSearch", N_("Search events"), N_("Calendar"), "calendar", ["/", "Mod+f"], { fixed: true, noPalette: true }),
  c("calOpen", N_("Open the selected event"), N_("Calendar"), "calendar", ["Enter"], { fixed: true, noPalette: true }),
  c("calEdit", N_("Edit the open event"), N_("Calendar"), "calendar", ["e"], { fixed: true, noPalette: true }),
  c("calRefresh", N_("Refresh"), N_("Calendar"), "calendar", ["Mod+r", "F5"], { mac: ["Mod+Shift+n"], fixed: true, noPalette: true }),
  c("calDelete", N_("Delete the open event (asks first)"), N_("Calendar"), "calendar", ["#", "Delete", "Backspace"], { fixed: true, noPalette: true }),
  c("conNext", N_("Next / previous contact"), N_("Contacts"), "contacts", ["j", "k", "ArrowDown", "ArrowUp"], { fixed: true, noPalette: true }),
  c("conSearch", N_("Search contacts"), N_("Contacts"), "contacts", ["/", "Mod+f"], { fixed: true, noPalette: true }),
  c("conNew", N_("New contact"), N_("Contacts"), "contacts", ["c"], { native: ["Mod+n"], fixed: true, noPalette: true }),
  c("conEdit", N_("Edit the contact"), N_("Contacts"), "contacts", ["e"], { fixed: true, noPalette: true }),
  c("conDelete", N_("Delete the contact (asks first)"), N_("Contacts"), "contacts", ["#", "Delete", "Backspace"], { fixed: true, noPalette: true }),
  c("conRefresh", N_("Refresh"), N_("Contacts"), "contacts", ["Mod+r", "F5"], { mac: ["Mod+Shift+n"], fixed: true, noPalette: true }),
  c("conWrite", N_("Write to them"), N_("Contacts"), "contacts", ["Enter"], { fixed: true, noPalette: true }),
  c("taskNext", N_("Next / previous task"), N_("Tasks"), "tasks", ["j", "k", "ArrowDown", "ArrowUp"], { fixed: true, noPalette: true }),
  c("taskOpen", N_("Open the task"), N_("Tasks"), "tasks", ["Enter", "e"], { fixed: true, noPalette: true }),
  c("taskDone", N_("Mark as done or not done"), N_("Tasks"), "tasks", ["Space", "x"], { fixed: true, noPalette: true }),
  c("taskDelete", N_("Delete the task (asks first)"), N_("Tasks"), "tasks", ["#", "Delete", "Backspace"], { fixed: true, noPalette: true }),
  c("taskNew", N_("New task"), N_("Tasks"), "tasks", ["c"], { native: ["Mod+n"], fixed: true, noPalette: true }),
  c("taskSearch", N_("Search tasks"), N_("Tasks"), "tasks", ["/", "Mod+f"], { fixed: true, noPalette: true }),
  c("taskRefresh", N_("Refresh"), N_("Tasks"), "tasks", ["Mod+r", "F5"], { mac: ["Mod+Shift+n"], fixed: true, noPalette: true }),
  c("taskClose", N_("Close the open task"), N_("Tasks"), "tasks", ["Escape"], { fixed: true, noPalette: true }),
];
export const COMMAND = new Map(COMMANDS.map((d) => [d.id, d]));
/** The commands whose shortcuts can be changed in Settings. */
export const CUSTOMIZABLE = COMMANDS.filter((d) => !d.fixed);

/** Shortcuts the system, the browser or the desktop app's menu take: never given to a command. */
// (⌘Z is Undo the last action outside text fields, ⌘F searches the view: neither is the page's own)
export const RESERVED: Record<string, string> = {
  "Mod+c": N_("Copy"), "Mod+v": N_("Paste"), "Mod+x": N_("Cut"), "Mod+q": N_("Quit"), "Mod+w": N_("Close the window"),
  "Mod+p": N_("Print"), "Tab": N_("Move the focus"), "Shift+Tab": N_("Move the focus"),
};
// (⌘N is New Message, New Event… as the view is: the menu item says the first)
for (const d of COMMANDS) for (const n of d.native ?? []) RESERVED[n] ??= d.label;

/** A command's default shortcuts on this platform: a Mac has some more. */
export const defaultKeys = (d: CommandDef, mac = isMac): string[] => (mac && d.mac ? [...d.keys, ...d.mac] : d.keys);

// ------------------------------------------------------------------ keys
const MODS = ["Mod", "Ctrl", "Alt", "Shift"] as const;
const NAMED: Record<string, string> = {
  enter: "Enter", return: "Enter", escape: "Escape", esc: "Escape", delete: "Delete", del: "Delete", backspace: "Backspace", tab: "Tab", space: "Space",
  arrowup: "ArrowUp", arrowdown: "ArrowDown", arrowleft: "ArrowLeft", arrowright: "ArrowRight", up: "ArrowUp", down: "ArrowDown", left: "ArrowLeft", right: "ArrowRight",
  home: "Home", end: "End", pageup: "PageUp", pagedown: "PageDown", insert: "Insert", plus: "Plus",
};
const isLetter = (k: string) => k.length === 1 && k.toLowerCase() !== k.toUpperCase();
const isNamed = (k: string) => Object.values(NAMED).includes(k) || /^F([1-9]|1[0-9]|2[0-4])$/.test(k);

/** One key in the canonical form ("Mod+Shift+k"), or null when it is not one ("Mod+", "Ctrl+Foo"). */
export function normalizeCombo(s: string): string | null {
  const str = s.trim();
  if (!str) return null;
  // a "+" key on its own or at the end ("Mod++")
  const parts = str === "+" ? ["+"] : str.endsWith("++") ? [...str.slice(0, -2).split("+"), "+"] : str.split("+");
  let key = parts.pop()!;
  const mods = new Set<string>();
  // Ctrl is Mod, unless ⌘ (Mod, Cmd, Meta) is there too: then it is the Mac's Control key beside it
  const words = parts.map((p) => p.trim().toLowerCase());
  const cmdToo = words.some((m) => m === "mod" || m === "cmd" || m === "meta" || m === "⌘");
  for (const m of words) {
    if (m === "mod" || m === "cmd" || m === "meta" || m === "⌘") mods.add("Mod");
    else if (m === "ctrl" || m === "control" || m === "⌃") mods.add(cmdToo ? "Ctrl" : "Mod");
    else if (m === "alt" || m === "option" || m === "opt" || m === "⌥") mods.add("Alt");
    else if (m === "shift" || m === "⇧") mods.add("Shift");
    else return null;
  }
  if (!key) return null;
  if (key === "+") key = "Plus";
  else if (key === " ") key = "Space";
  else if (key.length > 1) {
    const named = NAMED[key.toLowerCase()] ?? (/^f\d{1,2}$/i.test(key) ? key.toUpperCase() : null);
    if (!named || !isNamed(named)) return null;
    key = named;
  } else if (isLetter(key)) {
    if (key !== key.toLowerCase()) mods.add("Shift"); // "I" is Shift+i
    key = key.toLowerCase();
  } else if (!mods.has("Mod") && !mods.has("Alt")) mods.delete("Shift");
  if (mods.has("Ctrl") && !mods.has("Mod")) return null; // (only beside ⌘) // "#" is "#", whatever it takes to type it
  return [...MODS.filter((m) => mods.has(m)), key].join("+");
}

/** A shortcut (one key or a sequence) in the canonical form, or null when any part of it is not a key. */
export function parseShortcut(s: string): string | null {
  const seq = s.trim().split(/\s+/).filter(Boolean);
  if (!seq.length || seq.length > 3) return null;
  const out = seq.map(normalizeCombo);
  return out.every((x): x is string => !!x) ? out.join(" ") : null;
}

export interface KeyLike { key: string; metaKey?: boolean; ctrlKey?: boolean; altKey?: boolean; shiftKey?: boolean }
/**
 * The key an event is, in the canonical form; null for a modifier on its own (and keys that are not keys). Mod is ⌘ on a
 * Mac, where Ctrl is left to the text fields' own keys (Ctrl K deletes to the end of the line): no key with Ctrl alone is a
 * command, only Ctrl with ⌘ ("Mod+Ctrl+a", ⌃⌘A).
 */
export function comboFromEvent(e: KeyLike, mac = isMac): string | null {
  const k = e.key;
  if (!k || k === "Dead" || k === "Unidentified" || k === "Process" || ["Shift", "Control", "Alt", "Meta", "OS", "CapsLock", "Fn", "AltGraph"].includes(k)) return null;
  if (mac && e.ctrlKey && !e.metaKey) return null;
  const mods: string[] = [];
  if (mac ? e.metaKey : e.metaKey || e.ctrlKey) mods.push("Mod");
  if (mac && e.ctrlKey) mods.push("Ctrl");
  if (e.altKey) mods.push("Alt");
  let key = k === " " ? "Space" : k === "+" ? "Plus" : k;
  if (key.length === 1) {
    if (isLetter(key)) { if (e.shiftKey || key !== key.toLowerCase()) mods.push("Shift"); key = key.toLowerCase(); }
    else if (e.shiftKey && mods.length) mods.push("Shift"); // with Mod/Alt the character may not show the Shift
  } else {
    if (!isNamed(key)) return null;
    if (e.shiftKey) mods.push("Shift");
  }
  return [...MODS.filter((m) => mods.includes(m)), key].join("+");
}

/**
 * What a key press may mean, the likeliest first: the key as pressed, then, for a character that is no letter and is typed
 * with Option (a Mac: ⌥8 is "[" on Swedish, Norwegian, Finnish, Danish and German keyboards) or AltGr (Windows reports
 * Ctrl+Alt), the character alone. So "[" and "]" work on those keyboards too, while a shortcut written with Alt still wins.
 */
export function combosFromEvent(e: KeyLike, mac = isMac): string[] {
  const first = comboFromEvent(e, mac);
  if (!first) return [];
  const k = e.key;
  if (k.length !== 1 || isLetter(k) || k === " " || e.metaKey) return [first];
  const typedWith = mac ? e.altKey && !e.ctrlKey : e.altKey && e.ctrlKey; // Option on a Mac, AltGr elsewhere
  if (!typedWith) return [first];
  const bare = comboFromEvent({ key: k, shiftKey: e.shiftKey }, mac);
  return bare && bare !== first ? [first, bare] : [first];
}
/** Of the ways a key press may be read, the first that means something among `ids` (else the first). */
export function lookupEvent(map: KeyMap, ids: Iterable<string>, pending: string[], combos: string[]): { combo: string; exact: string[]; prefix: boolean } | null {
  const list = [...ids];
  let firstHit: { combo: string; exact: string[]; prefix: boolean } | null = null;
  for (const combo of combos) {
    const r = { combo, ...lookup(map, list, [...pending, combo]) };
    if (r.exact.length || r.prefix) return r;
    firstHit ??= r;
  }
  return firstHit;
}

// ------------------------------------------------------------------ showing them
export const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform ?? "");
const SHOW: Record<string, string> = { ArrowUp: "↑", ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→", Escape: "Esc", Plus: "+", PageUp: "Page Up", PageDown: "Page Down" };

/** The keys to show for a shortcut, one list per step of a sequence: "Mod+Shift+k" → [["⌘", "Shift", "K"]]. */
export function shortcutKeys(s: string, mac = isMac): string[][] {
  return s.split(" ").filter(Boolean).map((combo) => {
    const parts = combo === "Plus" ? ["Plus"] : combo.split("+");
    const key = parts.pop()!;
    // (⌃ first, as a Mac writes ⌃⌘A)
    const mods = [...parts.filter((m) => m === "Ctrl"), ...parts.filter((m) => m !== "Ctrl")]
      .map((m) => (m === "Mod" ? (mac ? "⌘" : "Ctrl") : m === "Ctrl" ? (mac ? "⌃" : "Ctrl") : m === "Alt" ? (mac ? "⌥" : "Alt") : m));
    const shown = SHOW[key] ?? (isLetter(key) ? (parts.length ? key.toUpperCase() : key) : key);
    return [...mods, shown];
  });
}
/** A shortcut as words, as tooltips write them: "⌘ K", "Shift I", "g then i". */
export function formatShortcut(s: string, mac = isMac): string {
  return shortcutKeys(s, mac).map((k) => k.join(" ")).join(` ${t("then")} `);
}

/**
 * A command's first shortcut as a tooltip writes it ("e", "⌘ K", "g then i"), from the keys as they are now (Settings may
 * have changed or removed them), else the desktop menu's own; "" when it has none.
 */
export function hintOf(id: string, map: KeyMap, mac = isMac): string {
  const k = map[id]?.[0] ?? COMMAND.get(id)?.native?.[0];
  return k ? formatShortcut(k, mac) : "";
}
/** A label with its key after it, as a tooltip: "Archive (e)", or just "Archive" when the command has no key. */
export function withHint(label: string, hint: string): string {
  return hint ? `${label} (${hint})` : label;
}

// ------------------------------------------------------------------ custom shortcuts
/** The shortcuts changed in Settings: a command's own list (empty: none), the others keep their defaults. */
export type CustomMap = Record<string, string[]>;
export type KeyMap = Record<string, string[]>;

/** Read what Settings kept, dropping what is not (or no longer) a command or a key. */
export function parseCustom(json: string | null | undefined): CustomMap {
  if (!json) return {};
  let raw: unknown;
  try { raw = JSON.parse(json); } catch { return {}; }
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return {};
  const out: CustomMap = {};
  for (const [id, v] of Object.entries(raw as Record<string, unknown>)) {
    const d = COMMAND.get(id);
    if (!d || d.fixed || !Array.isArray(v)) continue;
    out[id] = [...new Set(v.map((s) => (typeof s === "string" ? parseShortcut(s) : null)).filter((s): s is string => !!s))];
  }
  return out;
}

/** Every command's shortcuts: the changed ones, else the defaults (a Mac's, or the others'). */
export function effectiveMap(custom: CustomMap = {}, mac = isMac): KeyMap {
  const out: KeyMap = {};
  for (const d of COMMANDS) out[d.id] = d.fixed ? defaultKeys(d, mac) : custom[d.id] ?? defaultKeys(d, mac);
  return out;
}

/** Whether keys of two scopes can be pressed in the same place. */
export function overlaps(a: Scope, b: Scope) {
  if (a === "composer" || b === "composer") return a === b;
  return a === b || a === "app" || b === "app";
}

export interface Conflict { id: string; other: string; keys: string; otherKeys: string; reason: "same" | "prefix" | "reserved" }
/**
 * What clashes with `id`'s shortcuts: another command's in a place both work (the same keys, or one is how the other's
 * sequence starts, so it could never be reached), or a key the system or the desktop app takes.
 */
export function conflictsOf(id: string, map: KeyMap): Conflict[] {
  const d = COMMAND.get(id);
  if (!d) return [];
  const out: Conflict[] = [];
  for (const keys of map[id] ?? []) {
    if (RESERVED[keys] && !(d.native ?? []).includes(keys)) out.push({ id, other: "", keys, otherKeys: keys, reason: "reserved" });
    for (const o of COMMANDS) {
      if (o.id === id || !overlaps(d.scope, o.scope) || d.notIn?.includes(o.scope) || o.notIn?.includes(d.scope)) continue;
      for (const ok of [...(map[o.id] ?? []), ...(o.native ?? [])]) {
        if (ok === keys) out.push({ id, other: o.id, keys, otherKeys: ok, reason: "same" });
        else if (ok.startsWith(`${keys} `) || keys.startsWith(`${ok} `)) out.push({ id, other: o.id, keys, otherKeys: ok, reason: "prefix" });
      }
    }
  }
  return out;
}
/** Every clash of the changeable commands, each pair once. */
export function allConflicts(map: KeyMap): Conflict[] {
  const seen = new Set<string>();
  const out: Conflict[] = [];
  for (const d of CUSTOMIZABLE) for (const x of conflictsOf(d.id, map)) {
    const k = [x.id, x.other].sort().join("|") + `|${[x.keys, x.otherKeys].sort().join("|")}`;
    if (seen.has(k)) continue;
    seen.add(k); out.push(x);
  }
  return out;
}
/** Explain a clash in a sentence for Settings. */
export function describeConflict(x: Conflict, mac = isMac): string {
  if (x.reason === "reserved") return t("{keys} is taken by the system or the app's menu ({what}).", { keys: formatShortcut(x.keys, mac), what: t(RESERVED[x.keys] ?? "") });
  const label = COMMAND.get(x.other)?.label;
  const other = label ? t(label) : x.other;
  return x.reason === "same" ? t("{keys} is also “{other}”.", { keys: formatShortcut(x.keys, mac), other })
    : t("{keys} and {otherKeys} (“{other}”) start the same way, so one cannot be reached.", { keys: formatShortcut(x.keys, mac), otherKeys: formatShortcut(x.otherKeys, mac), other });
}

/**
 * What a sequence of keys pressed so far means among `ids` (the commands that can run here): the command it is, and
 * whether it is how a longer shortcut starts (wait for the next key).
 */
export function lookup(map: KeyMap, ids: Iterable<string>, seq: string[]): { exact: string[]; prefix: boolean } {
  const pressed = seq.join(" ");
  const exact: string[] = [];
  let prefix = false;
  for (const id of ids) for (const k of map[id] ?? []) {
    if (k === pressed) exact.push(id);
    else if (k.startsWith(`${pressed} `)) prefix = true;
  }
  return { exact, prefix };
}

/** Whether a key may set a command off while typing in a field: only with Mod or Alt, or a function key. */
export const worksInFields = (combo: string) => /^(Mod|Ctrl|Alt)\+/.test(combo) || /(^|\+)F\d+$/.test(combo);
