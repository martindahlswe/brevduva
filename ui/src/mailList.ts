/**
 * The pure parts of the message list (MailView.tsx): the request for a page, lists kept for coming back to them, merging
 * a fresh first page into what is shown, date headings, selecting rows, and what a bulk action does to a row and says
 * when it is done. No React, no page, so the tests run it as it is (ui/test/mailList.test.ts).
 */
import { folderName, folderPath, type BulkAction, type FilterKey, type Folder, type ListPage, type MessageItem, type SearchState, type SortKey } from "./api.ts";
import { smartScope } from "./extras.ts";
import { locale } from "./format.ts";
import { t, tn } from "./i18n.ts";

/** The first page is small (fastest first paint); later pages are bigger, so fast scrolling needs fewer round trips. */
export const PAGE = 50;
export const LATER_PAGE = 150;

/** What a list shows: the folder (or All inboxes, a smart folder, VIPs), a search in it, and how it is filtered and ordered. */
export interface ListQuery {
  folderId: string; accountId: string; search: SearchState | null | undefined; filter: FilterKey; sort: SortKey;
  threadMode: boolean; preview: boolean; category: string | null | undefined; unified: boolean; vip: boolean;
}

/** The request for a page of a list: the first page, or the one after `cursor`. */
export function listQuery(q: ListQuery, cursor?: ListPage["next"], limit = PAGE): string {
  const { search } = q;
  if (search) {
    return `/accounts/${q.accountId}/search?q=${encodeURIComponent(search.q)}&scope=${search.scope}&folderId=${q.folderId}${search.text ? "&text=1" : ""}&limit=${limit}` +
      (cursor ? `&beforeDate=${encodeURIComponent(cursor.date)}&beforeId=${cursor.id}` : "");
  }
  return `${q.vip ? "/vips" : q.unified ? "/unified" : `/folders/${q.folderId}`}/messages?limit=${limit}${q.filter !== "all" ? `&filter=${q.filter}` : ""}${q.sort !== "date_desc" ? `&sort=${q.sort}` : ""}${q.threadMode ? "&threads=1" : ""}${q.preview ? "&preview=1" : ""}${q.category ? `&category=${q.category}` : ""}${smartScope(q.folderId) ? `&scope=${smartScope(q.folderId)}` : ""}` +
    (cursor ? `&cursor=${encodeURIComponent(JSON.stringify({ v: cursor.v ?? cursor.date, id: cursor.id }))}` : "");
}

/** In conversation mode a row stands for a whole thread; its newest message can change, the thread does not. */
export const rowKey = (i: MessageItem, threadMode: boolean) => (threadMode && i.threadId ? `t${i.threadId}` : `m${i.id}`);

/**
 * Lists scrolled further than their first page, kept for this session: going back to a folder shows (and keeps) what was
 * loaded, and the fresh first page is merged in at the top, instead of fetching the later pages again. Bounded: a few lists.
 */
const MAX_LISTS = 8, MAX_LIST_ROWS = 1000;
export const lists = new Map<string, { items: MessageItem[]; next: ListPage["next"] }>();
export const keepList = (path: string, items: MessageItem[], next: ListPage["next"]) => {
  lists.delete(path);
  if (items.length <= PAGE) return;
  lists.set(path, { items: items.slice(0, MAX_LIST_ROWS), next: items.length > MAX_LIST_ROWS ? null : next });
  for (const k of lists.keys()) { if (lists.size <= MAX_LISTS) break; lists.delete(k); }
};

/** Whether a row would look and act the same: every field equal (lists item by item). */
export const sameItem = (a: MessageItem, b: MessageItem) => {
  const ka = Object.keys(a) as (keyof MessageItem)[];
  if (ka.length !== Object.keys(b).length) return false;
  return ka.every((k) => { const x = a[k], y = b[k]; return x === y || (Array.isArray(x) && Array.isArray(y) && x.length === y.length && x.every((v, i) => v === y[i])); });
};
/** `fresh`, keeping each unchanged item (and the whole list, when nothing changed) as the object already on screen, so memoized rows and the reader skip redrawing. */
export const reconcile = (cur: MessageItem[], fresh: MessageItem[]) => {
  const old = new Map(cur.map((i) => [i.id, i]));
  let same = cur.length === fresh.length;
  const out = fresh.map((i, n) => { const o = old.get(i.id); const r = o && sameItem(o, i) ? o : i; if (r !== cur[n]) same = false; return r; });
  return same ? cur : out;
};

/**
 * Put a fresh first page on top of what is shown: everything newer than its oldest row must be in it (otherwise it is gone);
 * older rows stay. (Other orders: only the rows already there are updated.)
 */
export const mergeHead = (cur: MessageItem[], p: ListPage, keyOf: (i: MessageItem) => string, newestFirst: boolean) => {
  if (!p.next) return reconcile(cur, p.items); // the page covers the whole folder
  if (!newestFirst) {
    const fresh = new Map(p.items.map((i) => [keyOf(i), i]));
    return reconcile(cur, cur.map((i) => fresh.get(keyOf(i)) ?? i));
  }
  const last = p.items[p.items.length - 1];
  const newer = (i: MessageItem) => !last || i.date > last.date || (i.date === last.date && Number(i.id) > Number(last.id));
  const fresh = new Set(p.items.map(keyOf));
  const kept = cur.filter((i) => !newer(i) && !fresh.has(keyOf(i)));
  return reconcile(cur, [...p.items, ...kept]);
};

/** The date heading a message falls under ("Today", "Last week", "November 2026"); weeks start on Monday. */
export function dateGroup(iso: string, now = new Date()): string {
  const d = new Date(iso);
  if (Number.isNaN(+d)) return "";
  const day = (y: number, m: number, n: number) => new Date(y, m, n).getTime();
  const [y, mo, n] = [now.getFullYear(), now.getMonth(), now.getDate()];
  const ts = +d, monday = day(y, mo, n - ((now.getDay() + 6) % 7));
  if (ts >= day(y, mo, n)) return t("Today");
  if (ts >= day(y, mo, n - 1)) return t("Yesterday");
  if (ts >= monday) return t("Earlier this week");
  if (ts >= monday - 7 * 86_400_000) return t("Last week");
  if (d.getFullYear() === y && d.getMonth() === mo) return t("Earlier this month");
  const month = d.toLocaleDateString(locale(), { month: "long", year: d.getFullYear() === y ? undefined : "numeric" });
  return month.charAt(0).toLocaleUpperCase() + month.slice(1); // a heading: Swedish writes months in lower case ("december 2026")
}

/** The list with date headings: headings and rows (`index` into items), a heading wherever the date group changes. */
export function dateEntries(items: { date: string }[], now?: Date): ({ head: string } | { index: number })[] {
  const out: ({ head: string } | { index: number })[] = [];
  let last: string | null = null;
  items.forEach((m, index) => { const g = dateGroup(m.date, now); if (g !== last) { out.push({ head: g }); last = g; } out.push({ index }); });
  return out;
}

/** The keys of the rows from `a` to `b` (either way round), both included. */
export const keysBetween = <T>(items: T[], keyOf: (i: T) => string, a: number, b: number) =>
  items.slice(Math.min(a, b), Math.max(a, b) + 1).map(keyOf);

/** A click on a row's checkbox: toggles that row; with Shift, adds the rows from the last clicked one (`from`) to it. */
export function toggledChecks<T>(cur: ReadonlySet<string>, items: T[], keyOf: (i: T) => string, index: number, from: number | null, shift: boolean): Set<string> {
  const nx = new Set(cur);
  const key = keyOf(items[index]!);
  if (shift && from != null) for (const k of keysBetween(items, keyOf, from, index)) nx.add(k);
  else if (nx.has(key)) nx.delete(key); else nx.add(key);
  return nx;
}

/** Shift+Down / Shift+Up: where the moving end of the selection goes, kept inside the list. */
export const extendTo = (count: number, cursor: number, step: number) => Math.max(0, Math.min(count - 1, cursor + step));

/** What a bulk action looks like on a row, so the screen can change before the server has answered (`label`: the label added or removed). */
export const rowAfter = (i: MessageItem, action: string, label: string): MessageItem =>
  action === "read" ? { ...i, seen: true, unseenCount: 0 } : action === "unread" ? { ...i, seen: false, unseenCount: Math.max(1, i.unseenCount ?? 0) }
  : action === "star" ? { ...i, flagged: true } : action === "unstar" ? { ...i, flagged: false }
  : action === "label" ? { ...i, labels: [...new Set([...(i.labels ?? []), label])] } : action === "unlabel" ? { ...i, labels: (i.labels ?? []).filter((l) => l !== label) } : i;

/** Whether an action takes the rows out of the list. */
export const removesRows = (action: BulkAction) => action === "move" || action === "delete" || action === "spam" || action === "notspam" || action === "snooze";

/** The messages and conversations a bulk action is for: in conversation mode a row is a whole thread (its messages in this folder). */
export const bulkIds = (rows: MessageItem[], threadMode: boolean) => ({
  messageIds: rows.filter((i) => !(threadMode && i.threadId)).map((i) => i.id),
  threadIds: rows.filter((i) => threadMode && i.threadId).map((i) => i.threadId),
});

/** Rows by account (the unified inbox's selection can span accounts; the server acts on one at a time), in the order first seen. */
export function byAccount(rows: MessageItem[]): Map<string, MessageItem[]> {
  const out = new Map<string, MessageItem[]>();
  for (const r of rows) out.set(r.accountId ?? "", [...(out.get(r.accountId ?? "") ?? []), r]);
  return out;
}

/** What a finished bulk action says: "Archived 3 messages", "Moved 1 message to Trash"; `forever`: deleted for good; `when`: a snooze's time in words. */
export function bulkDoneText(action: BulkAction, n: number, o: { target?: Folder; forever?: boolean; when: () => string }): string {
  return action === "move" ? (o.target?.specialUse === "\\Archive" ? tn("Archived {count} message", "Archived {count} messages", n) : tn("Moved {count} message to {folder}", "Moved {count} messages to {folder}", n, { folder: o.target ? folderPath(o.target) : "" }))
    : action === "copy" ? tn("Copied {count} message to {folder}", "Copied {count} messages to {folder}", n, { folder: o.target ? folderPath(o.target) : "" })
    : action === "delete" ? (o.forever ? tn("Deleted {count} message forever", "Deleted {count} messages forever", n) : tn("Moved {count} message to Trash", "Moved {count} messages to Trash", n))
    : action === "spam" ? tn("Reported {count} message as spam", "Reported {count} messages as spam", n) : action === "notspam" ? tn("Moved {count} message to Inbox", "Moved {count} messages to Inbox", n)
    : action === "snooze" ? tn("Snoozed {count} message until {when}", "Snoozed {count} messages until {when}", n, { when: o.when() }) : "";
}

/** The same for one message in a window of its own, which has no number to say: "Archived", "Moved to Trash". */
export function oneDoneText(action: BulkAction, o: { target?: Folder; forever?: boolean; when: () => string }): string {
  if (action === "move") return o.target?.specialUse === "\\Archive" ? t("Archived") : o.target ? t("Moved to {folder}", { folder: folderPath(o.target) }) : t("Moved to the folder");
  if (action === "copy") return o.target ? t("Copied to {folder}", { folder: folderPath(o.target) }) : t("Copied to the folder");
  if (action === "delete") return o.forever ? t("Deleted forever") : t("Moved to Trash");
  if (action === "spam") return t("Reported as spam");
  if (action === "notspam") return t("Moved to Inbox");
  if (action === "snooze") return t("Snoozed until {when}", { when: o.when() });
  return "";
}

/** A folder's name in the list's heading: "Inbox" for every Inbox, All inboxes by its own name. */
export const folderLabel = (f: { id?: string; name: string; specialUse: string | null }) => (f.specialUse === "\\Inbox" && f.id !== "unified" ? t("Inbox") : f.id === "unified" ? f.name : folderName(f));

/** An opened conversation's messages (kept oldest first) in the order the "threadOrder" setting shows them: as they
 *  are, or newest at the top. A copy when reversed, so the list it was given is left alone. */
export const inThreadOrder = <T,>(oldestFirst: T[], order: "oldest" | "newest"): T[] => (order === "newest" ? [...oldestFirst].reverse() : oldestFirst);
