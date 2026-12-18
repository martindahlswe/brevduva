/**
 * A time of day as the settings keep it, "HH:MM" on a 24-hour clock (quiet hours, notices.rs), and the pieces
 * TimePicker.tsx shows for it. The picker follows the app's time format (format.ts: uses12h), where a native
 * `<input type="time">` would follow the system's instead; the value saved is "HH:MM" either way.
 */

/** "18:05" → { h: 18, m: 5 }; anything else → null. */
export function parseHM(s: string): { h: number; m: number } | null {
  const r = /^(\d{1,2}):(\d{2})(?::\d{2})?$/.exec(s.trim());
  if (!r) return null;
  const h = Number(r[1]), m = Number(r[2]);
  return h < 24 && m < 60 ? { h, m } : null;
}

/** { 7, 5 } → "07:05". */
export const toHM = (h: number, m: number) => `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}`;

/** An hour of the day (0–23) on a 12-hour clock: 0 is 12 AM, 12 is 12 PM. */
export const to12 = (h: number) => ({ h12: h % 12 === 0 ? 12 : h % 12, pm: h >= 12 });

/** Back from a 12-hour clock: 12 AM is 0, 12 PM is 12. */
export const from12 = (h12: number, pm: boolean) => (h12 % 12) + (pm ? 12 : 0);

/** The hours a picker offers: 00–23, or 1–12 (12 first, as clocks show them). */
export const hourOptions = (h12: boolean): number[] =>
  h12 ? [12, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11] : Array.from({ length: 24 }, (_, i) => i);

/** The minutes a picker offers, every `step`, with the one already set when it is between them. */
export function minuteOptions(current: number, step = 5): number[] {
  const all = Array.from({ length: Math.ceil(60 / step) }, (_, i) => i * step);
  return all.includes(current) ? all : [...all, current].sort((a, b) => a - b);
}

/** A number as the picker shows it: "07", "00"; on a 12-hour clock the hour without the zero ("7"). */
export const pad2 = (n: number) => String(n).padStart(2, "0");

/**
 * The value after choosing hour `n` in the picker's hour list (12-hour: 1–12; 24-hour: 0–23), from `current`
 * ("HH:MM", or "" for no time): the minutes and AM/PM stay; from no time it is on the hour, and in the morning.
 */
export function withHour(current: string, n: number, h12: boolean): string {
  const was = parseHM(current);
  if (!h12) return toHM(n, was?.m ?? 0);
  return toHM(from12(n, was ? was.h >= 12 : false), was?.m ?? 0);
}
