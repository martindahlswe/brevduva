/**
 * Repeat rules (RFC 5545 RRULE) as the custom repeat dialog shows them, and back: every N days, weeks, months or years;
 * chosen weekdays; "the 2nd Tuesday", "the last weekday" or "the last day" of the month; ending never, on a day or after
 * a number of times. A rule this can't show (BYHOUR, several BYMONTHDAYs, BYWEEKNO and the like) reads as null: the
 * editor calls it "Custom repeat" and leaves it as it is. No DOM here, so the tests run it as it is (ui/test/repeat.test.ts).
 * The words are English or Swedish (i18n.ts): Swedish says the rule its own way ("Varannan vecka på måndag och onsdag"),
 * so it has its own describer rather than translated pieces.
 */
import { lang, t } from "./i18n.ts";

export type Freq = "DAILY" | "WEEKLY" | "MONTHLY" | "YEARLY";
export type Day = "MO" | "TU" | "WE" | "TH" | "FR" | "SA" | "SU";
export const DAYS: Day[] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
const WEEKDAYS: Day[] = ["MO", "TU", "WE", "TH", "FR"];
export const DAY_NAMES: Record<Day, string> = { MO: "Monday", TU: "Tuesday", WE: "Wednesday", TH: "Thursday", FR: "Friday", SA: "Saturday", SU: "Sunday" };
export const MONTH_NAMES = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAY_NAMES_SV: Record<Day, string> = { MO: "måndag", TU: "tisdag", WE: "onsdag", TH: "torsdag", FR: "fredag", SA: "lördag", SU: "söndag" };
const MONTH_NAMES_SV = ["januari", "februari", "mars", "april", "maj", "juni", "juli", "augusti", "september", "oktober", "november", "december"];
/** A weekday's name in the app's language ("Monday", "måndag"). */
export const dayName = (d: Day) => (lang() === "sv" ? DAY_NAMES_SV[d] : DAY_NAMES[d]);
/** A month's name in the app's language (0 is January). */
export const monthName = (m: number) => (lang() === "sv" ? MONTH_NAMES_SV[m] : MONTH_NAMES[m])!;

export interface RepeatForm {
  freq: Freq;
  /** every this many days, weeks, months or years (1 or more) */
  interval: number;
  /** WEEKLY: on these days (at least one) */
  days: Day[];
  /** MONTHLY and YEARLY: on the start's date ("day"), on the nth weekday ("nth"), the last weekday (Monday to Friday) or the last day */
  on: "day" | "nth" | "lastWeekday" | "lastDay";
  /** "nth": 1 to 5, or -1 for the last; and which day */
  nth: number;
  nthDay: Day;
  end: "never" | "until" | "count";
  /** "until": the last day it may happen, YYYY-MM-DD */
  until: string;
  /** "count": how many times in all */
  count: number;
}

const pad = (n: number) => String(n).padStart(2, "0");
const ymd = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
/** The weekday of a date, as RRULE names it. */
export const dayOf = (d: Date): Day => DAYS[(d.getDay() + 6) % 7]!;
const daysInMonth = (d: Date) => new Date(d.getFullYear(), d.getMonth() + 1, 0).getDate();
/** Which of its weekday in the month a date is: 1 to 5. */
export const nthOf = (d: Date) => Math.ceil(d.getDate() / 7);
/** Whether a date is the last of its weekday in the month. */
export const isLastOf = (d: Date) => d.getDate() + 7 > daysInMonth(d);

/** The form for a new custom repeat: like the event's start, ending never. */
export function defaultForm(start: Date, freq: Freq = "WEEKLY"): RepeatForm {
  const until = new Date(start.getFullYear(), start.getMonth() + 3, start.getDate());
  return { freq, interval: 1, days: [dayOf(start)], on: "day", nth: isLastOf(start) && nthOf(start) > 4 ? -1 : nthOf(start), nthDay: dayOf(start), end: "never", until: ymd(until), count: 10 };
}

/** UNTIL as a day: a date as it is; a date-time in UTC as the day it is here then; a floating one its own day. */
function untilDay(v: string): string | null {
  const m = /^(\d{4})(\d{2})(\d{2})(?:T(\d{2})(\d{2})(\d{2})(Z?))?$/.exec(v);
  if (!m) return null;
  if (m[4] !== undefined && m[7] === "Z") return ymd(new Date(Date.UTC(+m[1]!, +m[2]! - 1, +m[3]!, +m[4]!, +m[5]!, +m[6]!)));
  return `${m[1]}-${m[2]}-${m[3]}`;
}

const posInt = (v: string | undefined, max: number) => (v !== undefined && /^\d+$/.test(v) && +v >= 1 && +v <= max ? +v : null);
const plainDays = (v: string): Day[] | null => {
  const l = v.split(",");
  return l.every((d) => (DAYS as string[]).includes(d)) ? DAYS.filter((d) => l.includes(d)) : null;
};
const sameSet = (a: Day[], b: Day[]) => a.length === b.length && a.every((d) => b.includes(d));

/** An RRULE as the form shows it, for an event starting at `start`; null for one the form can't show. */
export function parseRule(rule: string, start: Date): RepeatForm | null {
  const parts: Record<string, string> = {};
  for (const p of rule.trim().replace(/^RRULE:/i, "").split(";")) {
    if (!p) continue;
    const i = p.indexOf("=");
    if (i < 1) return null;
    const k = p.slice(0, i).toUpperCase();
    if (k in parts) return null;
    parts[k] = p.slice(i + 1).toUpperCase();
  }
  const { FREQ, INTERVAL, COUNT, UNTIL, BYDAY, BYMONTHDAY, BYMONTH, BYSETPOS, WKST, ...rest } = parts;
  if (Object.keys(rest).length) return null;
  if (FREQ !== "DAILY" && FREQ !== "WEEKLY" && FREQ !== "MONTHLY" && FREQ !== "YEARLY") return null;
  const f = defaultForm(start, FREQ);
  if (INTERVAL !== undefined) { const n = posInt(INTERVAL, 1000); if (n === null) return null; f.interval = n; }
  if (COUNT !== undefined && UNTIL !== undefined) return null;
  if (COUNT !== undefined) { const n = posInt(COUNT, 10000); if (n === null) return null; f.end = "count"; f.count = n; }
  if (UNTIL !== undefined) { const d = untilDay(UNTIL); if (!d) return null; f.end = "until"; f.until = d; }
  // the week's first day only changes anything for weeks two or more apart
  if (WKST !== undefined && WKST !== "MO" && !(FREQ === "WEEKLY" && f.interval === 1)) return null;
  if (FREQ === "DAILY") {
    if (BYMONTHDAY !== undefined || BYMONTH !== undefined || BYSETPOS !== undefined) return null;
    if (BYDAY === undefined) return f;
    // "every weekday", as some apps write it: daily on chosen days is weekly on them
    const days = plainDays(BYDAY);
    if (!days || f.interval !== 1) return null;
    return { ...f, freq: "WEEKLY", days };
  }
  if (FREQ === "WEEKLY") {
    if (BYMONTHDAY !== undefined || BYMONTH !== undefined || BYSETPOS !== undefined) return null;
    if (BYDAY !== undefined) { const days = plainDays(BYDAY); if (!days?.length) return null; f.days = days; }
    return f;
  }
  // monthly and yearly: in the start's month (yearly), on one of the ways the form has
  if (FREQ === "YEARLY" && BYMONTH !== undefined && +BYMONTH !== start.getMonth() + 1) return null;
  if (BYMONTHDAY !== undefined) {
    if (BYDAY !== undefined || BYSETPOS !== undefined) return null;
    if (BYMONTHDAY === "-1") return { ...f, on: "lastDay" };
    return +BYMONTHDAY === start.getDate() ? f : null;
  }
  if (BYDAY === undefined) return BYSETPOS === undefined ? f : null;
  if (BYSETPOS !== undefined) {
    const days = plainDays(BYDAY);
    if (BYSETPOS === "-1" && days && sameSet(days, WEEKDAYS)) return { ...f, on: "lastWeekday" };
    // BYDAY=TU;BYSETPOS=2 is the 2nd Tuesday too
    const n = BYSETPOS === "-1" ? -1 : posInt(BYSETPOS, 5);
    if (days?.length === 1 && n !== null) return { ...f, on: "nth", nth: n, nthDay: days[0]! };
    return null;
  }
  const m = /^([+-]?\d)(MO|TU|WE|TH|FR|SA|SU)$/.exec(BYDAY);
  if (!m) return null;
  const n = +m[1]!;
  if (n !== -1 && (n < 1 || n > 5)) return null;
  return { ...f, on: "nth", nth: n, nthDay: m[2] as Day };
}

/** The RRULE a form makes for an event starting at `start` (UNTIL as a day: the server makes it the end of that day). */
export function toRule(f: RepeatForm, start: Date): string {
  const out = [`FREQ=${f.freq}`];
  if (f.interval > 1) out.push(`INTERVAL=${Math.floor(f.interval)}`);
  if (f.freq === "WEEKLY" && f.days.length && !sameSet(f.days, [dayOf(start)])) out.push(`BYDAY=${DAYS.filter((d) => f.days.includes(d)).join(",")}`);
  if (f.freq === "MONTHLY" || f.freq === "YEARLY") {
    const month = f.freq === "YEARLY" && f.on !== "day" ? [`BYMONTH=${start.getMonth() + 1}`] : [];
    if (f.on === "nth") out.push(...month, `BYDAY=${f.nth}${f.nthDay}`);
    else if (f.on === "lastWeekday") out.push(...month, `BYDAY=${WEEKDAYS.join(",")}`, "BYSETPOS=-1");
    else if (f.on === "lastDay") out.push(...month, "BYMONTHDAY=-1");
  }
  if (f.end === "count") out.push(`COUNT=${Math.max(1, Math.floor(f.count))}`);
  if (f.end === "until" && /^\d{4}-\d{2}-\d{2}$/.test(f.until)) out.push(`UNTIL=${f.until.replace(/-/g, "")}`);
  return out.join(";");
}

/** The editor's simple choices a form is the same as, if any ("weekly" for every week on the start's day, ending never). */
export function simpleOf(f: RepeatForm, start: Date): "daily" | "weekly" | "monthly" | "yearly" | null {
  if (f.interval !== 1 || f.end !== "never") return null;
  if (f.freq === "DAILY") return "daily";
  if (f.freq === "WEEKLY") return sameSet(f.days, [dayOf(start)]) ? "weekly" : null;
  return f.on === "day" ? (f.freq === "MONTHLY" ? "monthly" : "yearly") : null;
}

const ORDINALS_SV = ["första", "andra", "tredje", "fjärde", "femte"];
/** "1st", "2nd", "last" ("första", "andra", "sista" in Swedish). */
export const ordinal = (n: number) => (lang() === "sv" ? (n === -1 ? "sista" : ORDINALS_SV[n - 1] ?? `${n}:e`) : n === -1 ? "last" : `${n}${n % 10 === 1 && n !== 11 ? "st" : n % 10 === 2 && n !== 12 ? "nd" : n % 10 === 3 && n !== 13 ? "rd" : "th"}`);
const list = (l: string[]) => (l.length < 2 ? l.join("") : `${l.slice(0, -1).join(", ")} and ${l[l.length - 1]}`);
const dayText = (s: string) => { const [y, m, d] = s.split("-").map(Number); return `${d} ${MONTH_NAMES[m! - 1]} ${y}`; };

/** "Varannan", "Var 3:e" (an interval in Swedish; `neuter` for år: "Vartannat", "Vart 3:e"). */
/** "2:a", "3:e", "21:a" (a number as an ordinal, as Swedish writes it with digits). */
const numSv = (n: number) => `${n}:${(n % 10 === 1 || n % 10 === 2) && n % 100 !== 11 && n % 100 !== 12 ? "a" : "e"}`;
const everySv = (n: number, neuter = false) =>
  n === 1 ? "Varje" : n === 2 ? (neuter ? "Vartannat" : "Varannan") : `${neuter ? "Vart" : "Var"} ${numSv(n)}`;
const listSv = (l: string[]) => (l.length < 2 ? l.join("") : `${l.slice(0, -1).join(", ")} och ${l[l.length - 1]}`);

/** A form in Swedish: "Varannan vecka på måndag och onsdag, 10 gånger". */
function describeSv(f: RepeatForm, start: Date): string {
  let s: string;
  if (f.freq === "DAILY") s = `${everySv(f.interval)} dag`;
  else if (f.freq === "WEEKLY") {
    const days = DAYS.filter((d) => f.days.includes(d));
    s = f.interval === 1 && sameSet(days, WEEKDAYS) ? "Varje vardag" : f.interval === 1 && days.length === 7 ? "Varje dag" : `${everySv(f.interval)} vecka på ${listSv(days.map((d) => DAY_NAMES_SV[d]))}`;
  } else {
    const month = MONTH_NAMES_SV[start.getMonth()]!;
    const which = f.on === "nth" ? `den ${ordinal(f.nth)} ${DAY_NAMES_SV[f.nthDay]}en` : f.on === "lastWeekday" ? "den sista vardagen" : f.on === "lastDay" ? "den sista dagen" : null;
    if (f.freq === "MONTHLY") s = `${everySv(f.interval)} månad ${which ? `på ${which}` : `den ${numSv(start.getDate())}`}`;
    else s = `${everySv(f.interval, true)} år ${which ? `på ${which} i ${month}` : `den ${start.getDate()} ${month}`}`;
  }
  if (f.end === "count") s += f.count === 1 ? ", en gång" : `, ${f.count} gånger`;
  if (f.end === "until") { const [y, m, d] = f.until.split("-").map(Number); s += `, till och med ${d} ${MONTH_NAMES_SV[m! - 1]} ${y}`; }
  return s;
}

/** A form in words: "Every 2 weeks on Monday and Wednesday, 10 times". */
export function describe(f: RepeatForm, start: Date): string {
  if (lang() === "sv") return describeSv(f, start);
  const every = (unit: string) => (f.interval === 1 ? `Every ${unit}` : `Every ${f.interval} ${unit}s`);
  let s: string;
  if (f.freq === "DAILY") s = every("day");
  else if (f.freq === "WEEKLY") {
    const days = DAYS.filter((d) => f.days.includes(d));
    s = f.interval === 1 && sameSet(days, WEEKDAYS) ? "Every weekday" : f.interval === 1 && days.length === 7 ? "Every day" : `${every("week")} on ${list(days.map((d) => DAY_NAMES[d]))}`;
  } else {
    const month = MONTH_NAMES[start.getMonth()]!;
    const which = f.on === "nth" ? `the ${ordinal(f.nth)} ${DAY_NAMES[f.nthDay]}` : f.on === "lastWeekday" ? "the last weekday" : f.on === "lastDay" ? "the last day" : null;
    if (f.freq === "MONTHLY") s = `${every("month")} on ${which ?? `day ${start.getDate()}`}`;
    else s = `${every("year")} on ${which ? `${which} of ${month}` : `${start.getDate()} ${month}`}`;
  }
  if (f.end === "count") s += f.count === 1 ? ", once" : `, ${f.count} times`;
  if (f.end === "until") s += `, until ${dayText(f.until)}`;
  return s;
}

/** An RRULE in words, or "Custom repeat" for one the form can't show. */
export function describeRule(rule: string, start: Date): string {
  const f = rule ? parseRule(rule, start) : null;
  return f ? describe(f, start) : t("Custom repeat");
}
