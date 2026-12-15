import { useCallback, useEffect, useMemo, useRef } from "react";
import { getPref, setPref, usePref } from "./prefs.ts";
import { isTyping } from "./ui.tsx";
import { inFloat } from "./FloatWindow.tsx";
import {
  COMMAND, combosFromEvent, defaultKeys, effectiveMap, hintOf, lookupEvent, parseCustom, worksInFields, type CustomMap, type KeyMap,
} from "./shortcuts.ts";

/**
 * What the commands of shortcuts.ts do right now. The views that can do something offer it (useActions: App the app's, MailView
 * the list's and the open message's), each with whether it can be done now; the one key handler (installKeys) and the
 * palette run them by id. So a key, the palette and Settings always mean the same command.
 */
export interface Act {
  /** Whether it can be done now (on the open message or the selection); a key does nothing then, the palette hides it. */
  ok: boolean;
  run: () => void;
  /** Its name now, when that depends on what it acts on ("Unmute the conversation", "Not spam"). */
  label?: string;
  /** Not offered in the palette now (it still works from its key). */
  hide?: boolean;
  /** Whether this key press may set it off (an arrow key in the message scrolls it instead). */
  keyOk?: (e: KeyboardEvent) => boolean;
  /** Let the key do what it does as well (Enter on a button). */
  passKey?: boolean;
}
export type Acts = Partial<Record<string, Act>>;

const providers = new Map<string, { current: () => Acts }>();
/** Offer what this view can do; `build` is asked each time (a key press, the palette opening), so it sees the latest state. */
export function useActions(owner: string, build: () => Acts) {
  const ref = useRef(build);
  ref.current = build;
  useEffect(() => { providers.set(owner, ref); return () => { if (providers.get(owner) === ref) providers.delete(owner); }; }, [owner]);
}
/** Everything that can be asked for now (the later view wins a command both offer). */
export function currentActs(): Map<string, Act> {
  const out = new Map<string, Act>();
  for (const p of providers.values()) for (const [id, a] of Object.entries(p.current())) if (a) out.set(id, a);
  return out;
}

// ------------------------------------------------------------------ the keys
let cachedRaw: string | null = null, cached: KeyMap = effectiveMap();
/** Every command's shortcuts as they are now (Settings may have changed some). */
export function keyMap(): KeyMap {
  const raw = getPref("shortcuts");
  if (raw !== cachedRaw) { cachedRaw = raw; cached = effectiveMap(parseCustom(raw)); }
  return cached;
}
export function useKeyMap(): KeyMap {
  const [raw] = usePref("shortcuts");
  return useMemo(() => effectiveMap(parseCustom(raw)), [raw]);
}
export function customShortcuts(): CustomMap { return parseCustom(getPref("shortcuts")); }
/** Give a command these shortcuts (an empty list: none); null puts its defaults back. */
export function setShortcuts(id: string, keys: string[] | null) {
  const c = customShortcuts();
  const d = COMMAND.get(id);
  if (keys === null || (d && keys.join("\n") === defaultKeys(d).join("\n"))) delete c[id]; else c[id] = keys;
  setPref("shortcuts", Object.keys(c).length ? JSON.stringify(c) : "");
}
export function resetAllShortcuts() { setPref("shortcuts", ""); }
/** A command's first shortcut as a tooltip writes it ("e", "⌘ K", "g then i"), or "" without one. */
export function hintFor(id: string, map: KeyMap = keyMap()): string {
  return hintOf(id, map);
}
/**
 * hintFor for a view: the keys as they are now, and a new function when Settings changes them, so the tooltips and menus
 * that show a key re-render with the new one.
 */
export function useHints(): (id: string) => string {
  const map = useKeyMap();
  return useCallback((id: string) => hintOf(id, map), [map]);
}

/** Not while a dialog or a menu has the keys. */
const busy = () => !!document.querySelector(".modal-backdrop, .ctx, .menu-pop");
const SEQUENCE_WAIT = 1200;

/**
 * The one key handler of the main window. A key that starts a sequence ("g") waits for the next one, which then belongs to
 * the sequence alone (taken before anything else sees it: "g a" goes to Archive, it does not also reply to all). Any other
 * key runs the command it is, if that can be done now; nothing while typing in a field (except Mod or Alt keys meant to
 * work there, like ⌘K), in the composer, or while a dialog or a menu is open.
 */
export function installKeys(): () => void {
  let pending: string[] = [];
  let timer: ReturnType<typeof setTimeout> | undefined;
  const clear = () => { pending = []; clearTimeout(timer); };
  const fire = (a: Act, e: KeyboardEvent) => { if (!a.passKey) e.preventDefault(); a.run(); };
  // capture: the key after the start of a sequence
  const capture = (e: KeyboardEvent) => {
    if (!pending.length) return;
    const combos = combosFromEvent(e);
    if (!combos.length) return; // (Shift on its way to "g Shift+i")
    const acts = currentActs();
    const { combo, exact, prefix } = lookupEvent(keyMap(), acts.keys(), pending, combos)!;
    const seq = [...pending, combo];
    if (prefix && !exact.length) { pending = seq; clearTimeout(timer); timer = setTimeout(clear, SEQUENCE_WAIT); e.preventDefault(); e.stopImmediatePropagation(); return; }
    clear();
    e.preventDefault(); e.stopImmediatePropagation();
    const id = exact.find((x) => acts.get(x)!.ok && (acts.get(x)!.keyOk?.(e) ?? true));
    if (id) fire(acts.get(id)!, e);
  };
  const bubble = (e: KeyboardEvent) => {
    if (pending.length) return;
    let combos = combosFromEvent(e);
    if (!combos.length) return;
    if (inFloat(e.target) || busy()) return;
    const typing = isTyping(e.target);
    if (typing) combos = combos.filter(worksInFields);
    if (!combos.length || (typing && e.defaultPrevented)) return;
    const acts = currentActs();
    const map = keyMap();
    let ids = [...acts.keys()];
    if (typing) ids = ids.filter((id) => COMMAND.get(id)?.inFields);
    const { combo, exact, prefix } = lookupEvent(map, ids, [], combos)!;
    const id = exact.find((x) => acts.get(x)!.ok && (acts.get(x)!.keyOk?.(e) ?? true));
    if (id) { fire(acts.get(id)!, e); return; }
    if (prefix && !typing) { pending = [combo]; clearTimeout(timer); timer = setTimeout(clear, SEQUENCE_WAIT); }
  };
  window.addEventListener("keydown", capture, true);
  window.addEventListener("keydown", bubble);
  return () => { clear(); window.removeEventListener("keydown", capture, true); window.removeEventListener("keydown", bubble); };
}

