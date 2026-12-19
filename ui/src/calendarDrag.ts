/**
 * Moving an event by dragging it in the calendar: who may, and where it lands. In the day and week views an event moves to
 * the day and time under the pointer, on the grid's 15-minute steps; in the month view (and the all-day row) it moves by
 * whole days and keeps its time. It keeps its length, and its own time zone (the server writes the new moment in it). No
 * DOM here, so the tests run it as it is (ui/test/calendarDrag.test.ts).
 */

/** The grid's step, in minutes: where a dragged event's start lands. */
export const SLOT = 15;

/** What deciding whether an event may be dragged needs to know of it. */
export interface Movable {
  readOnly: boolean;
  organizer: string;
  attendees: { email: string }[];
  /** your answer when you are invited (someone else organizes it); null otherwise */
  myStatus: string | null;
  /** you organize it (the server says so: one of your addresses is its organizer) */
  isOrganizer?: boolean;
}

/**
 * Whether you may move it by dragging: in a calendar you can write to, an event you organize, or one of your own with
 * nobody invited. An invitation from someone else (or someone else's meeting in a shared calendar) is theirs to move.
 */
export function mayDrag(e: Movable): boolean {
  if (e.readOnly || e.myStatus != null) return false;
  const org = e.organizer.toLowerCase();
  const others = e.attendees.filter((a) => a.email.toLowerCase() !== org);
  return others.length === 0 || e.isOrganizer === true;
}

/** People to tell of a move: those invited, but the organizer. */
export const othersOf = (e: Pick<Movable, "organizer" | "attendees">) => e.attendees.filter((a) => a.email.toLowerCase() !== e.organizer.toLowerCase()).length;

/** Minutes into the day, on the grid's steps (the nearest), so the event still starts on the day. */
export function snap(minutes: number, slot = SLOT): number {
  const m = Math.round(minutes / slot) * slot;
  return Math.min(Math.max(m, 0), 24 * 60 - slot);
}

/** Whole days from one day to another, as on the calendar (a day with a clock change counts as one). */
export function daysBetween(a: Date, b: Date): number {
  return Math.round((Date.UTC(b.getFullYear(), b.getMonth(), b.getDate()) - Date.UTC(a.getFullYear(), a.getMonth(), a.getDate())) / 86_400_000);
}

/** The same clock time, `days` later (or earlier) and `minutes` on: across a clock change it still says the same time. */
export function wallAdd(d: Date, days: number, minutes = 0): Date {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + days, d.getHours(), d.getMinutes() + minutes, d.getSeconds(), d.getMilliseconds());
}

export interface Times { start: Date; end: Date }

/**
 * Dragged in the day or week view: `from` is where it was taken (the day, and the minutes into it its top showed at),
 * `to` the day and minutes (snapped) where its top is now. It starts there, as long as before.
 */
export function moveTimed(t: Times, from: { day: Date; minutes: number }, to: { day: Date; minutes: number }): Times {
  const start = wallAdd(t.start, daysBetween(from.day, to.day), to.minutes - from.minutes);
  return { start, end: new Date(start.getTime() + (t.end.getTime() - t.start.getTime())) };
}

/** Dragged in the month view (or the all-day row) from one day to another: whole days, at the same time and as long. */
export function moveByDays(t: Times, days: number): Times {
  const start = wallAdd(t.start, days);
  return { start, end: new Date(start.getTime() + (t.end.getTime() - t.start.getTime())) };
}

/** An all-day event's dates (YYYY-MM-DD, the end the day after its last), `days` later. */
export function moveDates(start: string, end: string, days: number): { start: string; end: string } {
  const shift = (s: string) => {
    const [y, m, d] = s.slice(0, 10).split("-").map(Number);
    const x = new Date(Date.UTC(y!, m! - 1, d! + days));
    return x.toISOString().slice(0, 10);
  };
  return { start: shift(start), end: shift(end) };
}

/** Which of a series' events a move is for: only the one dragged (an exception), or all of them by as much. */
export type MoveScope = "occurrence" | "series";

/**
 * The change to send (PATCH /api/calendar/event), as Edit sends one: the new start and end (moments, or dates for an
 * all-day event), the scope, and the start the dragged event had (a series moves by as much as it did). `notify` false:
 * the people invited are not mailed. Its time zone is not sent: the event keeps its own.
 */
export function moveBody(e: { start: string; allDay: boolean; recurring: boolean }, to: { start: string; end: string }, scope: MoveScope, notify: boolean) {
  return { start: to.start, end: to.end, allDay: e.allDay, scope: e.recurring ? scope : "series", occurrenceStart: e.start, ...(notify ? {} : { notify: false }) };
}
