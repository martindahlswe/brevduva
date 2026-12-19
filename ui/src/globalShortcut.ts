/**
 * The desktop app's system-wide New Message shortcut, as the core keeps it (/api/desktop/quick-compose, quick_combination
 * in core/src/settings.rs): modifiers in the order Ctrl, Alt, Shift, Super (⌘ on a Mac, the Windows key on Windows),
 * then the key by its place on the keyboard (KeyboardEvent.code: "KeyN", "Digit1", "F5"), joined by "+". Unlike the
 * app's own shortcuts (shortcuts.ts), Ctrl and ⌘ are told apart, and the key is the physical one, since ⌥ on a Mac
 * changes the character typed (⌥N types "˜"). Pure, tested in ui/test/globalShortcut.test.ts.
 */

export const QUICK_DEFAULT = "Ctrl+Alt+KeyN";

const MODS = ["Ctrl", "Alt", "Shift", "Super"] as const;
/** Keys besides letters, digits, the keypad's digits and F1–F24 (the same list as the core's). */
const NAMED: Record<string, string> = {
  Backquote: "`", Backslash: "\\", BracketLeft: "[", BracketRight: "]", Comma: ",", Equal: "=", Minus: "-", Period: ".", Quote: "'",
  Semicolon: ";", Slash: "/", Space: "Space", Enter: "Enter", Backspace: "Backspace", Tab: "Tab", Delete: "Delete", End: "End",
  Home: "Home", Insert: "Insert", PageDown: "Page Down", PageUp: "Page Up", ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→",
  ArrowUp: "↑", Escape: "Esc", NumpadAdd: "Num +", NumpadDecimal: "Num .", NumpadDivide: "Num /", NumpadEnter: "Num Enter",
  NumpadEqual: "Num =", NumpadMultiply: "Num *", NumpadSubtract: "Num -",
};

/** The key's label, or null when it is not a key a system-wide shortcut can use. */
function keyLabel(code: string): string | null {
  let m: RegExpExecArray | null;
  if ((m = /^Key([A-Z])$/.exec(code))) return m[1]!;
  if ((m = /^Digit([0-9])$/.exec(code))) return m[1]!;
  if ((m = /^Numpad([0-9])$/.exec(code))) return `Num ${m[1]}`;
  if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
  return NAMED[code] ?? null;
}

/** Whether a modifier that doesn't type is in it (Ctrl, Alt or Super): typing alone must never set it off. */
const hasCommandMod = (mods: string[]) => mods.some((m) => m !== "Shift");

/** A shortcut in the one written form, or null when it isn't one (as the core reads it). */
export function parseGlobal(s: string): string | null {
  const parts = s.trim().split("+").map((p) => p.trim());
  const key = parts.pop();
  if (!key || keyLabel(key) === null) return null;
  const mods = new Set<string>();
  for (const p of parts) {
    const m = ({ ctrl: "Ctrl", control: "Ctrl", alt: "Alt", option: "Alt", shift: "Shift", super: "Super", cmd: "Super", command: "Super", meta: "Super" } as Record<string, string>)[p.toLowerCase()];
    if (!m || mods.has(m)) return null;
    mods.add(m);
  }
  const ordered = MODS.filter((m) => mods.has(m));
  return hasCommandMod(ordered) ? [...ordered, key].join("+") : null;
}

export interface CodeLike { code: string; ctrlKey?: boolean; altKey?: boolean; shiftKey?: boolean; metaKey?: boolean }
/**
 * What a key press makes while recording: the shortcut; "modifier" for a modifier on its own (wait for the key);
 * "needs-modifier" for a key without Ctrl, Alt or Super; "unknown" for a key that can't be used.
 */
export function globalFromEvent(e: CodeLike): { combo: string } | { wait: "modifier" | "needs-modifier" | "unknown" } {
  if (/^(Shift|Control|Alt|Meta|OS|Super|Hyper|CapsLock|Fn)(Left|Right)?$/.test(e.code) || !e.code) return { wait: "modifier" };
  if (keyLabel(e.code) === null) return { wait: "unknown" };
  const mods = MODS.filter((m) => (m === "Ctrl" ? e.ctrlKey : m === "Alt" ? e.altKey : m === "Shift" ? e.shiftKey : e.metaKey));
  if (!hasCommandMod(mods)) return { wait: "needs-modifier" };
  return { combo: [...mods, e.code].join("+") };
}

/** The keys to show, as the system writes them: "Ctrl+Alt+KeyN" → ["⌃", "⌥", "N"] on a Mac, ["Ctrl", "Alt", "N"] elsewhere. */
export function globalKeys(s: string, platform: string): string[] {
  const parts = s.split("+");
  const key = parts.pop() ?? "";
  const mac = platform === "darwin";
  const label: Record<string, string> = mac ? { Ctrl: "⌃", Alt: "⌥", Shift: "⇧", Super: "⌘" }
    : { Ctrl: "Ctrl", Alt: "Alt", Shift: "Shift", Super: platform === "win32" ? "Win" : "Super" };
  return [...parts.map((m) => label[m] ?? m), keyLabel(key) ?? key];
}

const IN_APP_NAMED = new Set(["Space", "Enter", "Backspace", "Tab", "Delete", "End", "Home", "Insert", "PageDown", "PageUp", "ArrowDown", "ArrowLeft", "ArrowRight", "ArrowUp", "Escape"]);
/**
 * The same keys as the app's own shortcuts write them (shortcuts.ts: Mod is ⌘ on a Mac and Ctrl elsewhere), to find a
 * clash with one; null when no shortcut of the app's can be those keys.
 */
export function inAppForm(s: string, mac: boolean): string | null {
  const parts = s.split("+");
  const code = parts.pop() ?? "";
  if (parts.includes(mac ? "Ctrl" : "Super")) return null;
  let key: string | null = null;
  let m: RegExpExecArray | null;
  if ((m = /^Key([A-Z])$/.exec(code))) key = m[1]!.toLowerCase();
  else if ((m = /^Digit([0-9])$/.exec(code))) key = m[1]!;
  else if (/^F\d+$/.test(code) || IN_APP_NAMED.has(code)) key = code;
  if (!key) return null;
  const mods = [parts.includes(mac ? "Super" : "Ctrl") && "Mod", parts.includes("Alt") && "Alt", parts.includes("Shift") && "Shift"].filter(Boolean);
  return [...mods, key].join("+");
}
