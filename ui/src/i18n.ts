import { Fragment, createElement, useSyncExternalStore, type ReactNode } from "react";
import { getPref, onPrefChange } from "./prefs.ts";
import sv from "./locales/sv.ts";
import { serverSv } from "./locales/svServer.ts";

/**
 * The app's languages: English, and Swedish (Settings → Appearance → Language). No library: a few functions and one
 * catalogue per language.
 *
 * The key is the English text itself. The code reads as it always did (`t("Mark as read")`), English needs no catalogue,
 * and anything not translated yet simply shows in English. The Swedish catalogue (locales/sv.ts and the files it
 * gathers, one per part of the app) maps each English text to its Swedish one; test/i18n.test.ts checks that every
 * text the code asks for (`t("…")`, `tn("…", "…", n)`, `N_("…")`) is in it.
 *
 * - `t(text, params)`: the text in the chosen language, with `{name}` filled in from params.
 * - `tn(one, other, count, params)`: the form for this count ("1 message" / "3 messages"); `{count}` is the number,
 *   written as the language writes numbers. The Swedish entry is keyed by the English `other` form and has both forms.
 * - `tNode(text, params)`: as `t`, where a parameter is a React element (a <b>, a link, keys).
 * - `N_(text)`: marks a text kept in a constant (a command's label, a menu's items) for the catalogue check; it is
 *   translated where it is shown, with `t(x.label)`.
 * - One English word with two meanings gets a context after "|": `t("Archive|folder")` is "Arkiv", `t("Archive")` (the
 *   command) "Arkivera"; English shows the part before the "|".
 *
 * A component that shows texts re-renders when the language changes if it, or a parent, calls `useLang()` (App and each
 * window's root do, and so do the memoised ones). A `useMemo` that builds texts lists the language among its inputs.
 */
export type Lang = "en" | "sv";
export type LangPref = "auto" | Lang;
export type Plural = { one: string; other: string };
export type Entry = string | Plural;
export type Catalogue = Record<string, Entry>;
type Params = Record<string, string | number | null | undefined>;

let override: Lang | null = null;
/** Tests: speak this language whatever the settings say (null: follow them again). */
export function setLangOverride(l: Lang | null) { override = l; }

/** The system's language as Brevduva can speak it: Swedish for any sv (sv-SE, sv-FI), otherwise English. */
export function systemLang(): Lang {
  const n = typeof navigator !== "undefined" ? navigator.language ?? "" : "";
  return /^sv(-|_|$)/i.test(n) ? "sv" : "en";
}

/** The language the app speaks now: the setting, or the system's when it is Automatic. Outside a page (tests): English. */
export function lang(): Lang {
  if (override) return override;
  if (typeof window === "undefined" || typeof localStorage === "undefined") return "en";
  const p = getPref("lang");
  return p === "sv" || p === "en" ? p : systemLang();
}

/** The locale for Intl in the chosen language ("sv-SE"; English: undefined, the system's own conventions). */
export const intlLocale = (): string | undefined => (lang() === "sv" ? "sv-SE" : undefined);

/** Re-renders the component when the language changes (here or in another window); returns it. */
export function useLang(): Lang {
  return useSyncExternalStore(onPrefChange, lang, () => "en" as Lang);
}

const CATALOGUES: Record<Lang, Catalogue | null> = { en: null, sv };

/** The English of a key: without its "|context". */
const english = (key: string) => { const i = key.indexOf("|"); return i < 0 ? key : key.slice(0, i); };

const fill = (s: string, params?: Params) =>
  params ? s.replace(/\{(\w+)\}/g, (m, k: string) => (k in params && params[k] != null ? String(params[k]) : m)) : s;

/** The text in the chosen language, `{name}` filled in from params. */
export function t(text: string, params?: Params): string {
  const e = CATALOGUES[lang()]?.[text];
  const s = typeof e === "string" ? e : e ? e.other : english(text);
  return fill(s, params);
}

let pluralRules: { l: Lang; r: Intl.PluralRules } | null = null;
/** "one" or "other" for this count in the chosen language. */
export function pluralOf(count: number): "one" | "other" {
  const l = lang();
  if (pluralRules?.l !== l) pluralRules = { l, r: new Intl.PluralRules(l === "sv" ? "sv" : "en") };
  return pluralRules.r.select(count) === "one" ? "one" : "other";
}

/** The form of the text for `count`: `tn("{count} message", "{count} messages", n)`. */
export function tn(one: string, other: string, count: number, params?: Params): string {
  const e = CATALOGUES[lang()]?.[other];
  const forms: Plural = e && typeof e === "object" ? e : typeof e === "string" ? { one: e, other: e } : { one: english(one), other: english(other) };
  return fill(forms[pluralOf(count)], { count: fmtCount(count), ...params });
}

/** As t, where a parameter may be an element: `tNode("Press {key} for help", { key: <kbd>?</kbd> })`. */
export function tNode(text: string, params: Record<string, ReactNode>): ReactNode {
  const s = t(text);
  const out: ReactNode[] = [];
  let last = 0, i = 0;
  for (const m of s.matchAll(/\{(\w+)\}/g)) {
    if (!(m[1]! in params)) continue;
    if (m.index! > last) out.push(s.slice(last, m.index));
    out.push(createElement(Fragment, { key: i++ }, params[m[1]!]));
    last = m.index! + m[0].length;
  }
  if (last < s.length) out.push(s.slice(last));
  return createElement(Fragment, null, ...out);
}

/** Marks a text for the catalogue (it is translated where shown, with t). */
export const N_ = <T extends string>(text: T): T => text;

let numberFmt: { l: Lang; f: Intl.NumberFormat } | null = null;
/** A count in a sentence: "1 234 meddelanden" in Swedish; in English as the app always wrote it, "1234 messages" (a
 *  sentence that grouped its count passes `{ count: fmtNumber(n) }`). */
export const fmtCount = (n: number): string => (lang() === "sv" ? fmtNumber(n) : String(n));

/** A number as the chosen language writes it ("1 234" in Swedish, "1,234" in English). */
export function fmtNumber(n: number): string {
  const l = lang();
  if (numberFmt?.l !== l) numberFmt = { l, f: new Intl.NumberFormat(intlLocale()) };
  return numberFmt.f.format(n);
}

/**
 * A text the service made (an error, a sync problem, a refusal), in the chosen language. The service answers in English
 * (as NCMail does, and its answers are checked against NCMail's), so its words are translated here: whole texts first,
 * then known patterns, then sentence by sentence; whatever is not known stays as it came.
 */
export function serverText(text: string | null | undefined): string {
  if (!text) return text ?? "";
  if (lang() !== "sv") return text;
  return serverSv(text);
}

/** Calls `fn` with the language now and whenever it changes (the desktop app's menus, the page's lang attribute). */
export function onLangChange(fn: (l: Lang) => void): () => void {
  let last = lang();
  fn(last);
  return onPrefChange(() => { const l = lang(); if (l !== last) { last = l; fn(l); } });
}
