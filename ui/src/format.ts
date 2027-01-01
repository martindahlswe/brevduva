import { getPref, onPrefChange } from "./prefs.ts";
import { lang } from "./i18n.ts";

/**
 * Every date and time the app shows goes through here, so one screen never mixes 12- and 24-hour times or
 * "7 December" with "December 7". The "dateStyle" setting picks the convention: "auto" follows this browser,
 * "24h" is day-month with a 24-hour clock, "12h" is month-day with a 12-hour clock. In Swedish (i18n.ts) the words and the
 * order are Swedish whatever the style ("7 december 2026", "mån 7"); the style still picks the clock (Automatic: 24-hour).
 */
export type DateStyle = "auto" | "24h" | "12h";
const LOCALE: Record<DateStyle, string | undefined> = { auto: undefined, "24h": "en-GB", "12h": "en-US" };

let cache = new Map<string, Intl.DateTimeFormat>();
onPrefChange(() => { cache = new Map(); });

/** The locale the formatters use (undefined: the browser's own). */
export const locale = (): string | undefined => (lang() === "sv" ? "sv-SE" : LOCALE[(getPref("dateStyle") as DateStyle) ?? "auto"] ?? undefined);

function dtf(opts: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const style = getPref("dateStyle") as DateStyle;
  const sv = lang() === "sv";
  const key = (sv ? "sv:" : "") + style + JSON.stringify(opts);
  let f = cache.get(key);
  if (!f) {
    const o = { ...opts };
    if (o.hour !== undefined || o.timeStyle !== undefined) {
      if (style === "24h") o.hourCycle = "h23";
      else if (style === "12h") o.hourCycle = "h12";
    }
    f = new Intl.DateTimeFormat(sv ? "sv-SE" : LOCALE[style] ?? [], o);
    cache.set(key, f);
  }
  return f;
}

// ---- the same words in every engine. Chromium (Electron) and WebKit (the Tauri app on a Mac) bring their own date data,
// and three shapes come out differently in English; these give Chromium's in both (docs/history/webview-spike.md, finding 16). ----

/** A date with a time: "Dec 9, 2026, 2:05 PM", where WebKit says "Dec 9, 2026 at 2:05 PM". */
const joinComma = (f: Intl.DateTimeFormat, d: Date) =>
  f.formatToParts(d).map((p) => (p.type === "literal" && p.value === " at " ? ", " : p.value)).join("");
/** Weekday and day: US English puts the day first ("9 Wed"), where WebKit says "Wed 9"; other languages as they come. */
function dayFirst(f: Intl.DateTimeFormat, d: Date) {
  const { locale } = f.resolvedOptions();
  if (!/^en(-US)?(-u-.*)?$/.test(locale)) return f.format(d);
  const parts = f.formatToParts(d);
  const day = parts.find((p) => p.type === "day")?.value, weekday = parts.find((p) => p.type === "weekday")?.value;
  return day && weekday ? `${day} ${weekday}` : f.format(d);
}
/** A range of times on a 24-hour clock: "14:05–15:30", where WebKit says "14:05 – 15:30". */
const tightRange = (s: string) => (uses12h() ? s : s.replace(/\s+–\s+/, "–"));

const TIME: Intl.DateTimeFormatOptions = { hour: "numeric", minute: "2-digit" };
/** "14:00" or "2:00 PM". */
export const fmtTime = (d: Date) => dtf(TIME).format(d);
/** "14:00–15:30" or "2:00 – 3:30 PM". */
export const fmtTimeRange = (a: Date, b: Date) => {
  const f = dtf(TIME);
  try { return tightRange(f.formatRange(a, b)); } catch { return `${f.format(a)}–${f.format(b)}`; }
};
/** An hour on the calendar's time axis: "08:00" or "8 AM". */
export const fmtHour = (h: number) => dtf(uses12h() ? { hour: "numeric" } : TIME).format(new Date(2000, 0, 1, h));
/** Whether the chosen convention uses a 12-hour clock. */
export const uses12h = () => dtf(TIME).resolvedOptions().hour12 === true;
/** The words for before and after noon on the chosen 12-hour clock: ["AM", "PM"] in English. */
export const dayPeriods = (): [string, string] => {
  const f = dtf({ hour: "numeric", hourCycle: "h12" });
  const word = (h: number) => f.formatToParts(new Date(2000, 0, 1, h)).find((p) => p.type === "dayPeriod")?.value ?? (h < 12 ? "AM" : "PM");
  return [word(9), word(21)];
};
/** "Monday 7 December 2026" or "Monday, December 7, 2026". */
export const fmtLongDay = (d: Date) => dtf({ weekday: "long", day: "numeric", month: "long", year: "numeric" }).format(d);
/** "December 2026". */
export const fmtMonth = (d: Date) => dtf({ month: "long", year: "numeric" }).format(d);
/** "7 Dec" or "Dec 7". */
export const fmtShortDate = (d: Date) => dtf({ day: "numeric", month: "short" }).format(d);
/** "7 Dec 2026" or "Dec 7, 2026". */
export const fmtMediumDate = (d: Date) => dtf({ day: "numeric", month: "short", year: "numeric" }).format(d);
/** "7 December 2026" or "December 7, 2026"; without a year, "7 December". */
export const fmtLongDate = (d: Date, year = true) => dtf(year ? { day: "numeric", month: "long", year: "numeric" } : { day: "numeric", month: "long" }).format(d);
/** "Mon". */
export const fmtWeekday = (d: Date) => dtf({ weekday: "short" }).format(d);
/** "Mon 7" or "7 Mon" (column heads). */
export const fmtDayShort = (d: Date) => dayFirst(dtf({ weekday: "short", day: "numeric" }), d);
/** "Monday 7 December 2026" (dateStyle full). */
export const fmtFullDate = (d: Date) => dtf({ dateStyle: "full" }).format(d);
/** "7 Dec 2026, 14:00" or "Dec 7, 2026, 2:00 PM". */
export const fmtDateTime = (d: Date) => joinComma(dtf({ day: "numeric", month: "short", year: "numeric", hour: "numeric", minute: "2-digit" }), d);
const thisYear = (d: Date, now: Date) => d.getFullYear() === now.getFullYear();
/** "7 Dec, 14:00"; in another year than now with it: "7 Dec 2025, 14:00". */
export const fmtStamp = (d: Date, now = new Date()) =>
  thisYear(d, now) ? joinComma(dtf({ day: "numeric", month: "short", hour: "numeric", minute: "2-digit" }), d) : fmtDateTime(d);
/** An event within one day: "Thursday 31 December, 13:00–14:00", with the year when it is another one than now. */
export const fmtDayTimes = (a: Date, b: Date | null, now = new Date()) =>
  `${thisYear(a, now) ? dtf({ weekday: "long", day: "numeric", month: "long" }).format(a) : fmtLongDay(a)}, ${b && +b !== +a ? fmtTimeRange(a, b) : fmtTime(a)}`;
/** "7–13 December 2026", "30 November – 6 December 2026", "28 Dec 2026 – 3 Jan 2027" (two years: short) or the month-first forms. */
export const fmtDayRange = (a: Date, b: Date) => {
  const f = dtf({ day: "numeric", month: a.getFullYear() === b.getFullYear() ? "long" : "short", year: "numeric" });
  try { return f.formatRange(a, b); } catch { return `${f.format(a)} – ${f.format(b)}`; }
};
/** Days without their year, for a narrow title: "29–31 December", "30 Dec – 1 Jan". */
export const fmtDaysOnly = (a: Date, b: Date) => {
  const f = dtf({ day: "numeric", month: a.getMonth() === b.getMonth() ? "long" : "short" });
  // (a range over New Year would say both years)
  if (a.getFullYear() !== b.getFullYear()) return `${f.format(a)} – ${f.format(b)}`;
  try { return f.formatRange(a, b); } catch { return `${f.format(a)} – ${f.format(b)}`; }
};
/** Any other shape, through the same convention. */
export const fmtWith = (d: Date, opts: Intl.DateTimeFormatOptions) => joinComma(dtf(opts), d);
