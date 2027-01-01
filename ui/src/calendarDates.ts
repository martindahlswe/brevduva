/**
 * The calendar's date maths and words (Calendar.tsx): days in local time (all-day events are plain dates), the clock in
 * another time zone, the range and heading of each view, an event's time and repeat in words, and where timed events sit
 * in a day's column. No DOM here, so the tests run it as it is (ui/test/calendarDates.test.ts).
 */
import { fmtDayRange, fmtDaysOnly, fmtLongDay, fmtMonth, fmtShortDate, fmtTime, fmtTimeRange, fmtWith } from "./format.ts";
import { describeRule } from "./repeat.ts";
import { N_, t, tn } from "./i18n.ts";

/** An event as the server sends it (dav/routes.ts). */
export interface CalEvent {
  id: string; calendarId: string; color: string; readOnly: boolean; uid: string; recurrenceId: string;
  title: string; start: string; end: string; allDay: boolean; location: string; description: string; status: string;
  recurring: boolean; repeat: string; organizer: string; attendees: { email: string; name: string; status: string }[];
  /** the zone its times are written in: an IANA name, "UTC", or "" (all-day, or no zone) */
  timeZone: string;
  /** its reminder, in minutes before the start (negative: after); null without one */
  reminder: number | null;
  /** your answer when you are invited (not the organizer); null otherwise */
  myStatus: string | null;
  /** the series' repeat rule (RRULE) as written; "" without one */
  rrule?: string;
  /** you organize it (one of your addresses is its organizer) */
  isOrganizer?: boolean;
}
/** "three": three days from the chosen one, a phone's week (phoneView). */
export type View = "day" | "three" | "week" | "month" | "year" | "agenda";
/** The view a phone shows for the chosen one: seven days and twelve months side by side have no room there. */
export const phoneView = (v: View): View => (v === "week" ? "three" : v === "year" ? "month" : v);

/** The reminders the event editor offers (minutes before the start; null: none). Labels are shown with t(). */
export const REMINDERS: { value: number | null; label: string }[] = [
  { value: null, label: N_("None") }, { value: 0, label: N_("At the start") }, { value: 5, label: N_("5 minutes before") }, { value: 10, label: N_("10 minutes before") },
  { value: 15, label: N_("15 minutes before") }, { value: 30, label: N_("30 minutes before") }, { value: 60, label: N_("1 hour before") }, { value: 120, label: N_("2 hours before") },
  { value: 1440, label: N_("1 day before") }, { value: 2880, label: N_("2 days before") },
];

// ---- dates (local time; all-day events are plain dates) ----
export const sod = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate());
export const addDays = (d: Date, n: number) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);
export const sow = (d: Date) => addDays(sod(d), -((d.getDay() + 6) % 7)); // weeks start on Monday
export const pad = (n: number) => String(n).padStart(2, "0");
export const ymd = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
export const hm = (d: Date) => `${pad(d.getHours())}:${pad(d.getMinutes())}`;
export const parseDay = (s: string) => { const [y, m, d] = s.slice(0, 10).split("-").map(Number); return new Date(y!, m! - 1, d!); };
export const startOf = (e: CalEvent) => (e.allDay ? parseDay(e.start) : new Date(e.start));
export const endOf = (e: CalEvent) => (e.allDay ? parseDay(e.end) : new Date(e.end));
// ---- time zones (new events are written in yours; an event keeps its own) ----
export const myZone = () => { try { return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC"; } catch { return "UTC"; } };
export const zoneList = (): string[] => { try { return (Intl as unknown as { supportedValuesOf(k: string): string[] }).supportedValuesOf("timeZone"); } catch { return []; } };
export const isZone = (tz: string) => { try { new Intl.DateTimeFormat("en", { timeZone: tz }); return true; } catch { return false; } };
/** The date (YYYY-MM-DD) and time (HH:MM) a moment shows on a clock in a time zone. */
export function wallIn(d: Date, tz: string): { date: string; time: string } {
  if (tz === myZone() || !isZone(tz)) return { date: ymd(d), time: hm(d) };
  const p: Record<string, string> = {};
  for (const x of new Intl.DateTimeFormat("en-US", { timeZone: tz, year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).formatToParts(d)) p[x.type] = x.value;
  return { date: `${p.year}-${p.month}-${p.day}`, time: `${p.hour}:${p.minute}` };
}
/** The moment a date and time on a clock in a time zone stand for. */
export function atWall(date: string, time: string, tz: string): Date {
  if (tz === myZone() || !isZone(tz)) return new Date(`${date}T${time}`);
  const [y, mo, d] = date.split("-").map(Number), [h, mi] = time.split(":").map(Number);
  const want = Date.UTC(y!, mo! - 1, d!, h!, mi!);
  let at = want;
  for (let i = 0; i < 3; i++) { // the zone's offset at that moment, found by looking (twice is enough but at a change)
    const w = wallIn(new Date(at), tz), [wy, wmo, wd] = w.date.split("-").map(Number), [wh, wmi] = w.time.split(":").map(Number);
    const diff = want - Date.UTC(wy!, wmo! - 1, wd!, wh!, wmi!);
    if (!diff) break;
    at += diff;
  }
  return new Date(at);
}
/** "15 minutes before" and the like. */
export function reminderText(m: number): string {
  const known = REMINDERS.find((r) => r.value === m);
  if (known) return t(known.label);
  const a = Math.abs(m);
  if (m < 0) return a % 1440 === 0 ? tn("{count} day after the start", "{count} days after the start", a / 1440) : a % 60 === 0 ? tn("{count} hour after the start", "{count} hours after the start", a / 60) : tn("{count} minute after the start", "{count} minutes after the start", a);
  return a % 1440 === 0 ? tn("{count} day before", "{count} days before", a / 1440) : a % 60 === 0 ? tn("{count} hour before", "{count} hours before", a / 60) : tn("{count} minute before", "{count} minutes before", a);
}
export const sameDay = (a: Date, b: Date) => a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();

/** The days a view shows around a day: [first, the day after the last). */
export function rangeOf(view: View, anchor: Date): [Date, Date] {
  if (view === "day") return [sod(anchor), addDays(anchor, 1)];
  if (view === "three") return [sod(anchor), addDays(anchor, 3)];
  if (view === "week") return [sow(anchor), addDays(sow(anchor), 7)];
  if (view === "month") { const first = sow(new Date(anchor.getFullYear(), anchor.getMonth(), 1)); return [first, addDays(first, 42)]; }
  if (view === "year") return [new Date(anchor.getFullYear(), 0, 1), new Date(anchor.getFullYear() + 1, 0, 1)];
  return [sod(anchor), addDays(anchor, 30)];
}
/** The heading of a view: the day, the month, the year, or the range of days. */
export function titleOf(view: View, anchor: Date): string {
  if (view === "day") return fmtLongDay(anchor);
  if (view === "month") return fmtMonth(anchor);
  if (view === "year") return String(anchor.getFullYear());
  const [a, b] = rangeOf(view, anchor), last = addDays(b, -1);
  return fmtDayRange(a, last);
}
/** The same for a phone's title bar, where there is room for a few words: no year but this view's month. */
export function shortTitleOf(view: View, anchor: Date): string {
  if (view === "day") return fmtWith(anchor, { weekday: "short", day: "numeric", month: "long" });
  if (view === "month" || view === "year") return titleOf(view, anchor);
  if (view === "agenda") return t("From {date}", { date: fmtWith(anchor, { day: "numeric", month: "long" }) });
  const [a, b] = rangeOf(view, anchor);
  return fmtDaysOnly(a, addDays(b, -1));
}
/** How far the arrows go: a day, three, a week, a month, a year, or the agenda's 30 days. */
export const stepFrom = (view: View, a: Date, dir: number): Date =>
  view === "month" ? new Date(a.getFullYear(), a.getMonth() + dir, 1) : view === "year" ? new Date(a.getFullYear() + dir, 0, 1)
  : addDays(a, { day: 1, three: 3, week: 7, agenda: 30 }[view] * dir);
/** The order events are listed in within a day: all-day ones first, what began first above, the longest of those first. */
export const inDayOrder = (a: CalEvent, b: CalEvent) =>
  Number(b.allDay) - Number(a.allDay) || +startOf(a) - +startOf(b) || (a.allDay ? +endOf(b) - +endOf(a) : 0);
/**
 * Whether an all-day event goes on from the day before, and to the day after, as one bar: `days` lists what each day of a
 * row shows, in order; it does when the neighbouring day shows it at the same height.
 */
export function joins(days: CalEvent[][], day: number, at: number): { before: boolean; after: boolean } {
  const e = days[day]![at]!;
  const same = (d: number) => e.allDay && days[d]?.[at]?.id === e.id;
  return { before: same(day - 1), after: same(day + 1) };
}
/** A place that is only a link, as it is shown: "meet.example/office". Anything else: null. */
export function linkPlace(place: string): { url: string; shown: string } | null {
  const url = place.trim();
  return /^https?:\/\/[^\s/]+\S*$/i.test(url) ? { url, shown: url.replace(/^https?:\/\/(www\.)?/i, "").replace(/\/$/, "") } : null;
}
/** When an event is, in words: "Monday 7 December 2026, 14:00–15:00", "… · all day", or from one day to another. */
export function whenText(e: CalEvent): string {
  const s = startOf(e), en = endOf(e);
  if (e.allDay) {
    const last = addDays(en, -1);
    return sameDay(s, last) ? t("{day} · all day", { day: fmtLongDay(s) }) : `${fmtLongDay(s)} – ${fmtLongDay(last)}`;
  }
  return sameDay(s, en) ? `${fmtLongDay(s)}, ${fmtTimeRange(s, en)}` : `${fmtLongDay(s)} ${fmtTime(s)} – ${fmtLongDay(en)} ${fmtTime(en)}`;
}
/** When a copy was made, as people say it: "10:42", "yesterday 18:05", "3 Dec 09:12". */
export function fmtSince(iso: string): string {
  const d = new Date(iso), now = new Date();
  if (sameDay(d, now)) return fmtTime(d);
  if (sameDay(d, addDays(now, -1))) return t("yesterday {time}", { time: fmtTime(d) });
  return `${fmtShortDate(d)} ${fmtTime(d)}`;
}
const REPEAT_TEXT: Record<string, string> = { daily: N_("Every day"), weekly: N_("Every week"), monthly: N_("Every month"), yearly: N_("Every year"), custom: N_("Repeats") };
/** How an event repeats, in words: "Every week", "Every 2 weeks on Monday and Wednesday", "Custom repeat". */
export const repeatText = (e: CalEvent) => (e.repeat === "custom" ? describeRule(e.rrule ?? "", startOf(e)) : t(REPEAT_TEXT[e.repeat] ?? "Repeats"));

// ---- day and week: hours down, days across ----
/** The height of an hour in the time grid, in pixels. */
export const HOUR = 48;
/** An event in a day's column: where it sits, and which of how many columns side by side it takes. */
export interface Seg { e: CalEvent; top: number; height: number; col: number; cols: number }
/** The timed events of a day, placed: overlapping ones side by side, each cluster as wide as it needs. */
export function layoutDay(day: Date, events: CalEvent[]): Seg[] {
  const d0 = sod(day).getTime(), d1 = addDays(day, 1).getTime();
  const items = events.filter((e) => {
    if (e.allDay) return false;
    const s = startOf(e).getTime(), en = endOf(e).getTime();
    return (s < d1 && en > d0) || (s === en && s >= d0 && s < d1); // overlaps the day, or starts in it with no length
  }).map((e) => ({ e, s: Math.max(startOf(e).getTime(), d0), en: Math.min(endOf(e).getTime(), d1) }))
    .sort((a, b) => a.s - b.s || b.en - a.en);
  const out: Seg[] = [];
  let cluster: (Seg & { en: number })[] = [], clusterEnd = -Infinity, ends: number[] = [];
  const close = () => { const n = ends.length; for (const c of cluster) c.cols = n; cluster = []; ends = []; };
  for (const x of items) {
    if (x.s >= clusterEnd) { close(); clusterEnd = -Infinity; }
    const minEnd = Math.max(x.en, x.s + 20 * 60_000); // very short events still get room for a line of text
    let col = ends.findIndex((t) => t <= x.s);
    if (col < 0) { col = ends.length; ends.push(minEnd); } else ends[col] = minEnd;
    const seg = { e: x.e, top: ((x.s - d0) / 3_600_000) * HOUR, height: Math.max(((x.en - x.s) / 3_600_000) * HOUR, 20), col, cols: 1, en: minEnd };
    cluster.push(seg); out.push(seg);
    clusterEnd = Math.max(clusterEnd, minEnd);
  }
  close();
  return out;
}
