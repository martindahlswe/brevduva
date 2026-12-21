import { useSyncExternalStore } from "react";

/** Small settings kept in this browser. Components re-render when one changes (also across tabs). */
export type ThemeId = "auto" | "light" | "dark" | "macos" | "kde" | "gnome" | "denim" | "sapphire" | "quartz" | "indigo" | "onyx";
export type ListLayout = "comfortable" | "compact" | "preview" | "table";
const DEFAULTS = {
  /** Before the list layouts: "compact" was the comfortable rows without sender pictures (now listPictures off). */
  density: "comfortable" as "comfortable" | "compact",
  listLayout: "comfortable" as ListLayout, listPictures: true, listGroupDates: false, listPreviewLines: 2 as 1 | 2,
  /** The Table layout's columns (order, hidden, widths) and what the other layouts show on a row, as JSON (listColumns.ts: parseCols, parseShow); "" is the defaults. */
  listColumns: "", listShow: "",
  /** Where an opened message is shown: beside the list, under it, or over it (Back returns to the list). */
  readingPane: "right" as "right" | "below" | "off",
  /** The Inbox's offer to switch the split inbox on was answered or put away. */
  splitHintDone: false,
  /** The split inbox was on when last asked (the server keeps the switch; this is what every window last heard, screener.ts). */
  splitInbox: false,
  /** New messages are written as rich text or plain text (each message can switch). */
  composeFormat: "rich" as "rich" | "plain",
  /** A reply to a plain-text message starts as plain text, one to a rich message as rich text. */
  replyInOriginalFormat: true,
  /** The order of the messages in an opened conversation: "oldest" first (the newest at the bottom, as before there was a choice) or
   *  "newest" first (at the top). */
  threadOrder: "oldest" as "oldest" | "newest",
  undoSend: 10, threads: true, persist: true, readReceipt: false, theme: "auto" as ThemeId, dateStyle: "auto" as "auto" | "24h" | "12h",
  /** The smart folders in the sidebar: every account's starred mail, and every account's unread mail. */
  smartStarred: true, smartUnread: true,
  /** Each smart feature on or off (Settings › Smart features; smart.ts SMART_FEATURES): all on until turned off. */
  smartSummary: true, smartActions: true, smartWriting: true, smartTranslate: true, smartSearch: true, smartCatchUp: true,
  /** Smart features: a line under the sender when a message proposes a meeting or a time, to add it to the calendar (EventHint.tsx). */
  smartEventHints: true,
  /** Smart features: "Before this meeting" in an event's details, from the recent mail with its people (MeetingPrep.tsx). */
  smartMeetingPrep: true,
  /** Smart features: a filter described in plain words, in Settings › Filters (FilterInWords.tsx). */
  smartFilters: true,
  /** Smart features: a contact's new phone, title or company from their signature, under the sender (SignatureHint.tsx). */
  smartSignatures: true,
  /** At the start, offer the crash report the last run left (kept on this computer; nothing is sent by itself). */
  offerCrashReports: true,
  /** Keyboard shortcuts changed in Settings, as JSON (shortcuts.ts: parseCustom); "" is every default. */
  shortcuts: "",
  /** People's status from Nextcloud: a dot on their picture and their status message on their contact card (people.ts). */
  ncStatus: true,
  /** The app's language (i18n.ts): "auto" follows the system (Swedish for sv*, otherwise English). */
  lang: "auto" as "auto" | "en" | "sv" };
export type Prefs = typeof DEFAULTS;

const KEY = (k: string) => `ncmail.pref.${k}`;
const listeners = new Set<() => void>();
const LEGACY: Partial<Record<keyof Prefs, string>> = { threads: "ncmail.threads", persist: "ncmail.persist" };

export function getPref<K extends keyof Prefs>(k: K): Prefs[K] {
  const raw = localStorage.getItem(KEY(k)) ?? (LEGACY[k] ? localStorage.getItem(LEGACY[k]!) : null);
  if (raw == null && k === "listPictures") return (getPref("density") !== "compact") as Prefs[K]; // the old Compact density
  if (raw == null) return DEFAULTS[k];
  const d = DEFAULTS[k];
  if (typeof d === "boolean") return (raw !== "0" && raw !== "false") as Prefs[K];
  if (typeof d === "number") return (Number.isFinite(Number(raw)) ? Number(raw) : d) as Prefs[K];
  if (k === "listLayout" && !["comfortable", "compact", "preview", "table"].includes(raw!)) return d as Prefs[K];
  if (k === "composeFormat" && raw !== "rich" && raw !== "plain") return d as Prefs[K];
  if (k === "lang" && raw !== "auto" && raw !== "en" && raw !== "sv") return d as Prefs[K];
  if (k === "threadOrder" && raw !== "oldest" && raw !== "newest") return d as Prefs[K];
  return raw as Prefs[K];
}
export function setPref<K extends keyof Prefs>(k: K, v: Prefs[K]) {
  const raw = typeof v === "boolean" ? (v ? "1" : "0") : String(v);
  localStorage.setItem(KEY(k), raw);
  if (LEGACY[k]) localStorage.setItem(LEGACY[k]!, raw); // cache.ts reads the old keys at startup
  listeners.forEach((l) => l());
}
if (typeof window !== "undefined") window.addEventListener("storage", () => listeners.forEach((l) => l()));
/** Called whenever a setting changes, here or in another tab; returns a function that stops it. */
export function onPrefChange(fn: () => void): () => void { listeners.add(fn); return () => { listeners.delete(fn); }; }

export function usePref<K extends keyof Prefs>(k: K): [Prefs[K], (v: Prefs[K]) => void] {
  const v = useSyncExternalStore((cb) => { listeners.add(cb); return () => listeners.delete(cb); }, () => getPref(k));
  return [v, (x) => setPref(k, x)];
}
