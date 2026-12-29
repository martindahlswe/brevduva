/**
 * The pure parts of the smart folders (SmartFolders.tsx), "Make a filter from this message" (MakeFilter.tsx) and the
 * Tasks view (Tasks.tsx): no React, no page, so they are tested on their own (ui/test/extras.test.ts).
 */
import { N_, t } from "./i18n.ts";

// ---- smart folders ----

export type SmartScope = "starred" | "unread";
/** The smart folder a folder id names ("unified:starred", "unified:unread"), or null. */
export const smartScope = (id: string | null | undefined): SmartScope | null =>
  id === "unified:starred" ? "starred" : id === "unified:unread" ? "unread" : null;
/** All inboxes, a smart folder or VIPs' mail ("vip", vips.tsx): lists across accounts. */
export const acrossAccounts = (id: string | null | undefined) => id === "unified" || id === "vip" || !!smartScope(id);

// ---- a filter from a message ----

export interface FilterHints { accountId: string; from: string; fromName: string; to: { name: string; address: string }[] | null; subject: string; listId: string | null }
export interface FilterPick { key: string; label: string; field: string; op: string; value: string }

/** What a filter made from a message could test: the sender, the mailing list (or else the first recipient), the subject. */
export function picksOf(h: FilterHints): FilterPick[] {
  const out: FilterPick[] = [];
  // the sender's address exactly (as the Screener does): "contains" would also catch jumbo@x.test for bo@x.test
  if (h.from) out.push({ key: "from", label: t("From"), field: "from", op: "address-is", value: h.from });
  if (h.listId) out.push({ key: "list", label: t("Mailing list"), field: "list-id", op: "contains", value: h.listId });
  else if (h.to?.[0]?.address) out.push({ key: "to", label: t("To"), field: "to", op: "contains", value: h.to[0].address });
  const subject = h.subject.replace(/^\s*((re|fwd?|aw|sv|vs|wg)\s*:\s*)+/i, "").trim().slice(0, 200);
  if (subject) out.push({ key: "subject", label: t("Subject"), field: "subject", op: "contains", value: subject });
  return out;
}

// ---- tasks ----

export interface TaskLike { title: string; done: boolean; due: string | null; priority: number; completed: string | null }
const pad = (n: number) => String(n).padStart(2, "0");
export const localDay = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
/** The local day a due date falls on ("2027-01-02", or a moment's day here). */
export const dueDay = (due: string) => (due.length === 10 ? due : localDay(new Date(due)));
/** When it is due: a day at its end, a moment as it is. */
export const dueMs = (due: string) => (due.length === 10 ? new Date(`${due}T23:59:59`).getTime() : new Date(due).getTime());

/** Open tasks first, by due date (none last), priority (1 first, none last), title; done ones newest first. */
export function taskOrder(a: TaskLike, b: TaskLike): number {
  if (a.done !== b.done) return a.done ? 1 : -1;
  if (a.done && b.done) return (b.completed ?? "").localeCompare(a.completed ?? "");
  const da = a.due ? dueMs(a.due) : Infinity, db = b.due ? dueMs(b.due) : Infinity;
  if (da !== db) return da < db ? -1 : 1;
  const pa = a.priority || 10, pb = b.priority || 10;
  return pa - pb || a.title.localeCompare(b.title, undefined, { sensitivity: "base", numeric: true });
}

/** "Today", "Tomorrow", "Overdue · 3 Dec", "Fri 12 Dec 09:30" (the date and time written by `fmt`). */
export function dueLabel(due: string, now: Date, fmt: { date: (d: Date) => string; time: (d: Date) => string }): { text: string; late: boolean } {
  const d = due.length === 10 ? new Date(`${due}T00:00:00`) : new Date(due);
  const today = localDay(now), tomorrow = localDay(new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1));
  const dd = dueDay(due);
  const late = dueMs(due) < now.getTime();
  const time = due.length === 10 ? "" : ` ${fmt.time(d)}`;
  const when = (dd === today ? t("Today") : dd === tomorrow ? t("Tomorrow") : fmt.date(d)) + time;
  return { text: late && dd !== today ? t("Overdue · {when}", { when }) : when, late };
}

/** The headings open tasks stand under, in the order taskOrder puts them. */
export type TaskGroup = "late" | "today" | "week" | "later" | "none";
export const TASK_GROUPS: Record<TaskGroup, string> = { late: N_("Overdue"), today: N_("Today"), week: N_("This week"), later: N_("Later"), none: N_("No date") };
/** Which of them a due date belongs under (`weekEnd`: the first moment of next week). */
export function taskGroup(due: string | null, now: Date, weekEnd: Date): TaskGroup {
  if (!due) return "none";
  const at = dueMs(due);
  return at < now.getTime() ? "late" : dueDay(due) === localDay(now) ? "today" : at < weekEnd.getTime() ? "week" : "later";
}
/** The due date as its heading leaves it to say: no "Overdue", and under Today only the time (null: nothing left). */
export function dueUnder(group: TaskGroup, due: string, now: Date, fmt: { date: (d: Date) => string; time: (d: Date) => string }): string | null {
  const timed = due.length > 10, d = timed ? new Date(due) : new Date(`${due}T00:00:00`);
  if (group === "today") return timed ? fmt.time(d) : null;
  if (group === "late" && dueDay(due) !== localDay(now)) return fmt.date(d) + (timed ? ` ${fmt.time(d)}` : "");
  return dueLabel(due, now, fmt).text;
}

/** The search box's words, in lower case: a task is shown when its title, notes or categories have every one. */
export const taskWords = (q: string) => q.trim().toLowerCase().split(/\s+/).filter(Boolean);
/** The tasks a list shows (`listId` null: every list's), those the search finds, in order (taskOrder). */
export const tasksShown = <T extends TaskLike & { listId: string; note: string; categories: string[] }>(all: T[], listId: string | null, words: string[]) => all
  .filter((tk) => !listId || tk.listId === listId)
  .filter((tk) => !words.length || words.every((w) => `${tk.title} ${tk.note} ${tk.categories.join(" ")}`.toLowerCase().includes(w)))
  .sort(taskOrder);
/** j / k: the next or previous of `rows` from the one with `id` (from none: the first or the last), kept inside the list. */
export function stepTo<T extends { id: string }>(rows: T[], id: string | null, d: 1 | -1): T | null {
  if (!rows.length) return null;
  const i = rows.findIndex((tk) => tk.id === id);
  return rows[i < 0 ? (d > 0 ? 0 : rows.length - 1) : Math.max(0, Math.min(rows.length - 1, i + d))]!;
}
/** "09:30": a moment's time here, as the time field takes it. */
export const clockOf = (d: Date) => `${pad(d.getHours())}:${pad(d.getMinutes())}`;
/** A due date from the detail's fields: none, a day ("2027-01-02"), or a day and time here as a moment. */
export const dueFrom = (day: string, time: string) => (!day ? null : time ? new Date(`${day}T${time}`).toISOString() : day);

/** iCalendar's 1 (highest) to 9 (lowest) as the app names them. */
export const priorityName = (p: number) => (p === 0 ? "" : p <= 4 ? t("High") : p === 5 ? t("Medium") : t("Low"));
