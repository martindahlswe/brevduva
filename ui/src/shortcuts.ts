/**
 * Every command the keyboard, the command palette (⌘K) and the shortcut list (?) know, with its default shortcut: one list,
 * so the three cannot drift apart. Pure (no React, no page), so it is tested on its own (test/shortcuts.test.ts); what the
 * commands do lives with the views that can do them (commands.ts, MailView, App).
 *
 * A shortcut is written as its keys, a sequence separated by spaces ("g i": g, then i). One key is its modifiers and the key
 * joined by "+", modifiers in the order Mod, Alt, Shift: "e", "Shift+i", "Mod+k", "Shift+ArrowDown", "#". Mod is ⌘ on a Mac
 * and Ctrl elsewhere. Letters are lower case (Shift says it is a capital); other characters are as typed, without Shift
 * (which keyboard needs Shift for "#" or "?" differs), and named keys keep the browser's name ("Enter", "Delete", "ArrowUp").
 */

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
const MOVE = "Move around", ACT = "Act on messages", GO = "Go to", VIEW = "Views and windows", WRITE = "Writing";

export const COMMANDS: CommandDef[] = [
  c("palette", "Open the command palette", VIEW, "app", ["Mod+k"], { inFields: true, noPalette: true, icon: "search" }),
  c("help", "Keyboard shortcuts", VIEW, "app", ["?"], { icon: "help", words: "help keys list" }),
  c("search", "Search mail", MOVE, "mail", ["/"], { icon: "search", words: "find" }),
  c("next", "Next message", MOVE, "mail", ["j", "ArrowDown"], { noPalette: true }),
  c("prev", "Previous message", MOVE, "mail", ["k", "ArrowUp"], { noPalette: true }),
  c("open", "Open the message", MOVE, "mail", ["Enter"], { noPalette: true }),
  c("close", "Close the message, clear the selection or search", MOVE, "mail", ["Escape"], { noPalette: true }),
  c("prevTab", "Previous Inbox tab (split inbox)", MOVE, "mail", ["["], { words: "important newsletters notifications screener" }),
  c("nextTab", "Next Inbox tab (split inbox)", MOVE, "mail", ["]"], { words: "important newsletters notifications screener" }),
  c("goInbox", "Go to Inbox", GO, "app", ["g i"], { icon: "inbox" }),
  c("goSent", "Go to Sent", GO, "app", ["g s"], { icon: "send" }),
  c("goDrafts", "Go to Drafts", GO, "app", ["g d"], { icon: "draft" }),
  c("goArchive", "Go to Archive", GO, "app", ["g a"], { icon: "archive" }),
  c("goTrash", "Go to Trash", GO, "app", ["g t"], { icon: "trash" }),
  c("goJunk", "Go to Junk", GO, "app", ["g j"], { icon: "spam", words: "spam" }),
  c("goMail", "Go to Mail", GO, "app", [], { native: ["Mod+1"], icon: "mail" }),
  c("goCalendar", "Go to Calendar", GO, "app", [], { native: ["Mod+2"], icon: "calendar", words: "events" }),
  c("goContacts", "Go to Contacts", GO, "app", [], { native: ["Mod+3"], icon: "users", words: "people address book" }),
  c("goTasks", "Go to Tasks", GO, "app", [], { icon: "check", words: "todo to-do nextcloud tasks lists" }),
  c("goSettings", "Open Settings", GO, "app", [], { native: ["Mod+,"], icon: "settings", words: "preferences options" }),
  c("compose", "Write a new message", ACT, "mail", ["c"], { native: ["Mod+n"], icon: "compose", words: "new message compose" }),
  c("reply", "Reply", ACT, "mail", ["r"], { icon: "reply" }),
  c("replyAll", "Reply all", ACT, "mail", ["a"], { icon: "replyAll" }),
  c("replyList", "Reply to the mailing list", ACT, "mail", ["l"], { icon: "thread" }),
  c("forward", "Forward", ACT, "mail", ["f"], { icon: "forward" }),
  c("archive", "Archive", ACT, "mail", ["e"], { icon: "archive" }),
  c("delete", "Delete", ACT, "mail", ["#", "Delete", "Backspace"], { icon: "trash", words: "trash remove" }),
  c("spam", "Report spam", ACT, "mail", ["!"], { icon: "spam", words: "junk not spam" }),
  c("read", "Mark as read", ACT, "mail", ["Shift+i"], { icon: "mailOpen", words: "seen" }),
  c("unread", "Mark as unread", ACT, "mail", ["u"], { icon: "mail", words: "unseen" }),
  c("star", "Star or unstar", ACT, "mail", ["s"], { icon: "star", words: "flag" }),
  c("snooze", "Snooze…", ACT, "mail", ["b"], { icon: "clock", words: "later remind" }),
  c("mute", "Mute or unmute the conversation", ACT, "mail", ["m"], { icon: "bellOff", words: "ignore silence" }),
  c("move", "Move to…", ACT, "mail", ["v"], { icon: "move", words: "folder file" }),
  c("copy", "Copy to…", ACT, "mail", [], { icon: "copy", words: "folder" }),
  c("label", "Label…", ACT, "mail", [], { icon: "tag", words: "tag" }),
  c("select", "Select or deselect", ACT, "mail", ["x"], { noPalette: true }),
  c("extendDown", "Extend the selection down", ACT, "mail", ["Shift+ArrowDown"], { noPalette: true }),
  c("extendUp", "Extend the selection up", ACT, "mail", ["Shift+ArrowUp"], { noPalette: true }),
  c("selectAll", "Select all loaded", ACT, "mail", ["Mod+a"], { icon: "check" }),
  c("undo", "Undo the last action", ACT, "app", ["z"], { icon: "undo" }),
  c("refresh", "Refresh the folder", VIEW, "mail", [], { icon: "refresh", words: "reload sync check mail" }),
  c("readingPane", "Turn the reading pane on or off", VIEW, "app", [], { icon: "rows", words: "preview layout" }),
  c("threads", "Group into conversations on or off", VIEW, "mail", [], { icon: "thread", words: "threads" }),
  c("saveSearch", "Save this search…", VIEW, "mail", [], { icon: "plus" }),
  c("source", "View source and headers", VIEW, "mail", [], { icon: "info", words: "raw headers" }),
  c("makeFilter", "Make a filter from this message…", ACT, "mail", [], { icon: "filter", words: "rule sieve sort automatically" }),
  // the composer's own keys (the editor handles them; ⌘K there inserts a link, the palette stays out of it)
  c("send", "Send", WRITE, "composer", ["Mod+Enter"], { fixed: true, noPalette: true }),
  c("saveDraft", "Save the draft", WRITE, "composer", ["Mod+s"], { fixed: true, noPalette: true }),
  c("bold", "Bold", WRITE, "composer", ["Mod+b"], { fixed: true, noPalette: true }),
  c("italic", "Italic", WRITE, "composer", ["Mod+i"], { fixed: true, noPalette: true }),
  c("underline", "Underline", WRITE, "composer", ["Mod+u"], { fixed: true, noPalette: true }),
  c("link", "Insert a link", WRITE, "composer", ["Mod+k"], { fixed: true, noPalette: true }),
  c("numbered", "Numbered list", WRITE, "composer", ["Mod+Shift+7"], { fixed: true, noPalette: true }),
  c("bullets", "Bulleted list", WRITE, "composer", ["Mod+Shift+8"], { fixed: true, noPalette: true }),
  c("quote", "Quote", WRITE, "composer", ["Mod+Shift+b"], { fixed: true, noPalette: true }),
  c("editorUndo", "Undo", WRITE, "composer", ["Mod+z"], { fixed: true, noPalette: true }),
  c("composeClose", "Close (asks whether to save the draft)", WRITE, "composer", ["Escape"], { fixed: true, noPalette: true }),
  // Calendar's and Contacts' own keys (handled there)
  c("calToday", "Today", "Calendar", "calendar", ["t"], { fixed: true, noPalette: true }),
  c("calNext", "Next period", "Calendar", "calendar", ["j", "ArrowRight"], { fixed: true, noPalette: true }),
  c("calPrev", "Previous period", "Calendar", "calendar", ["k", "ArrowLeft"], { fixed: true, noPalette: true }),
  c("calDay", "Day", "Calendar", "calendar", ["d"], { fixed: true, noPalette: true }),
  c("calWeek", "Week", "Calendar", "calendar", ["w"], { fixed: true, noPalette: true }),
  c("calMonth", "Month", "Calendar", "calendar", ["m"], { fixed: true, noPalette: true }),
  c("calYear", "Year", "Calendar", "calendar", ["y"], { fixed: true, noPalette: true }),
  c("calAgenda", "Agenda", "Calendar", "calendar", ["a"], { fixed: true, noPalette: true }),
  c("calNew", "New event", "Calendar", "calendar", ["c"], { fixed: true, noPalette: true }),
  c("calSearch", "Search events", "Calendar", "calendar", ["/"], { fixed: true, noPalette: true }),
  c("calEdit", "Edit the open event", "Calendar", "calendar", ["e"], { fixed: true, noPalette: true }),
  c("calDelete", "Delete the open event (asks first)", "Calendar", "calendar", ["#", "Delete", "Backspace"], { fixed: true, noPalette: true }),
  c("conNext", "Next / previous contact", "Contacts", "contacts", ["ArrowDown", "ArrowUp"], { fixed: true, noPalette: true }),
  c("conSearch", "Search contacts", "Contacts", "contacts", ["/"], { fixed: true, noPalette: true }),
  c("conNew", "New contact", "Contacts", "contacts", ["c"], { fixed: true, noPalette: true }),
  c("conEdit", "Edit the contact", "Contacts", "contacts", ["e"], { fixed: true, noPalette: true }),
  c("conWrite", "Write to them", "Contacts", "contacts", ["Enter"], { fixed: true, noPalette: true }),
  c("taskNew", "New task", "Tasks", "tasks", ["c"], { fixed: true, noPalette: true }),
  c("taskSearch", "Search tasks", "Tasks", "tasks", ["/"], { fixed: true, noPalette: true }),
  c("taskClose", "Close the open task", "Tasks", "tasks", ["Escape"], { fixed: true, noPalette: true }),
];
export const COMMAND = new Map(COMMANDS.map((d) => [d.id, d]));
/** The commands whose shortcuts can be changed in Settings. */
export const CUSTOMIZABLE = COMMANDS.filter((d) => !d.fixed);

/** Shortcuts the system, the browser or the desktop app's menu take: never given to a command. */
export const RESERVED: Record<string, string> = {
  "Mod+c": "Copy", "Mod+v": "Paste", "Mod+x": "Cut", "Mod+z": "Undo typing", "Mod+q": "Quit", "Mod+w": "Close the window",
  "Mod+r": "Reload", "Mod+f": "Find on the page", "Mod+p": "Print", "Tab": "Move the focus", "Shift+Tab": "Move the focus",
};
for (const d of COMMANDS) for (const n of d.native ?? []) RESERVED[n] = d.label;

// ------------------------------------------------------------------ keys
const MODS = ["Mod", "Alt", "Shift"] as const;
const NAMED: Record<string, string> = {
  enter: "Enter", return: "Enter", escape: "Escape", esc: "Escape", delete: "Delete", del: "Delete", backspace: "Backspace", tab: "Tab", space: "Space",
  arrowup: "ArrowUp", arrowdown: "ArrowDown", arrowleft: "ArrowLeft", arrowright: "ArrowRight", up: "ArrowUp", down: "ArrowDown", left: "ArrowLeft", right: "ArrowRight",
  home: "Home", end: "End", pageup: "PageUp", pagedown: "PageDown", insert: "Insert", plus: "Plus",
};
const isLetter = (k: string) => k.length === 1 && k.toLowerCase() !== k.toUpperCase();
const isNamed = (k: string) => Object.values(NAMED).includes(k) || /^F([1-9]|1[0-9]|2[0-4])$/.test(k);

/** One key in the canonical form ("Mod+Shift+k"), or null when it is not one ("Mod+", "Ctrl+Foo"). */
export function normalizeCombo(s: string): string | null {
  const t = s.trim();
  if (!t) return null;
  // a "+" key on its own or at the end ("Mod++")
  const parts = t === "+" ? ["+"] : t.endsWith("++") ? [...t.slice(0, -2).split("+"), "+"] : t.split("+");
  let key = parts.pop()!;
  const mods = new Set<string>();
  for (const p of parts) {
    const m = p.trim().toLowerCase();
    if (m === "mod" || m === "cmd" || m === "ctrl" || m === "control" || m === "meta" || m === "⌘") mods.add("Mod");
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
  } else if (!mods.has("Mod") && !mods.has("Alt")) mods.delete("Shift"); // "#" is "#", whatever it takes to type it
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
 * Mac, where Ctrl is left to the text fields' own keys (Ctrl K deletes to the end of the line): no key with Ctrl is a command.
 */
export function comboFromEvent(e: KeyLike, mac = isMac): string | null {
  const k = e.key;
  if (!k || k === "Dead" || k === "Unidentified" || k === "Process" || ["Shift", "Control", "Alt", "Meta", "OS", "CapsLock", "Fn", "AltGraph"].includes(k)) return null;
  if (mac && e.ctrlKey) return null;
  const mods: string[] = [];
  if (mac ? e.metaKey : e.metaKey || e.ctrlKey) mods.push("Mod");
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
    const mods = parts.map((m) => (m === "Mod" ? (mac ? "⌘" : "Ctrl") : m === "Alt" ? (mac ? "⌥" : "Alt") : m));
    const shown = SHOW[key] ?? (isLetter(key) ? (parts.length ? key.toUpperCase() : key) : key);
    return [...mods, shown];
  });
}
/** A shortcut as words, as tooltips write them: "⌘ K", "Shift I", "g then i". */
export function formatShortcut(s: string, mac = isMac): string {
  return shortcutKeys(s, mac).map((k) => k.join(" ")).join(" then ");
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

/** Every command's shortcuts: the changed ones, else the defaults. */
export function effectiveMap(custom: CustomMap = {}): KeyMap {
  const out: KeyMap = {};
  for (const d of COMMANDS) out[d.id] = d.fixed ? d.keys : custom[d.id] ?? d.keys;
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
      if (o.id === id || !overlaps(d.scope, o.scope)) continue;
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
  if (x.reason === "reserved") return `${formatShortcut(x.keys, mac)} is taken by the system or the app's menu (${RESERVED[x.keys]}).`;
  const other = COMMAND.get(x.other)?.label ?? x.other;
  return x.reason === "same" ? `${formatShortcut(x.keys, mac)} is also “${other}”.`
    : `${formatShortcut(x.keys, mac)} and ${formatShortcut(x.otherKeys, mac)} (“${other}”) start the same way, so one cannot be reached.`;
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
export const worksInFields = (combo: string) => /^(Mod|Alt)\+/.test(combo) || /(^|\+)F\d+$/.test(combo);
