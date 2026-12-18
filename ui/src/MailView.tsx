import { createPortal } from "react-dom";
import { Fragment, memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import type { AccountSummary } from "@brevduva/shared";
import { load as cload, peek, prefetch, listPath } from "./cache.ts";
import {
  api, bulk, muteThreads, liveEvents, can, isShared, undoMove, fmtDate, fmtSize, folderName, folderPath, sortFolders, stripSubject, FILTER_LABELS, SORT_LABELS,
  type BulkAction, type FilterKey, type Folder, type ListPage, type MessageFull, type MessageItem, type SearchState, type SortKey,
} from "./api.ts";
import { Avatar } from "./ThreadBits.tsx";
import { Reader } from "./Reader.tsx";
import { Icon, folderIcon, type IconName } from "./icons.tsx";
import { EmptyState, IconButton, Menu, useDialog, useToast, type MenuItem } from "./ui.tsx";
import { clearLastUndo, setLastUndo } from "./undoStack.ts";
import { usePref, setPref, type ListLayout } from "./prefs.ts";
import { LIST_LAYOUTS } from "./listLayout.tsx";
import { COLS, DEFAULT_SHOW, SHOW_FIELDS, parseCols, parseShow, recipientsText, showsRecipients, shownCols, stringifyCols, tableTemplate, type ColId, type ShowField, type TableCols } from "./listColumns.ts";
import { ColumnsMenu, TableHead } from "./TableColumns.tsx";
import { recheckPending, usePendingChanges, useReach } from "./connection.ts";
import { Resizer } from "./Resizer.tsx";
import { nextAfter } from "./nextAfter.ts";
import { useContextMenu } from "./ContextMenu.tsx";
import { forwardAsAttachmentInit, forwardInit, replyInit, replyToListInit } from "./replies.ts";
import { MakeFilter, PickTime, SourceModal } from "./modals.tsx";
import { acrossAccounts, smartScope } from "./extras.ts";
import { timeMenu, whenLabel } from "./schedule.tsx";
import { cancelReminder, followUpMenu, followUpOf, remindMe, useFollowUps } from "./followUps.ts";
import { labelChipStyle, refreshLabels, useLabels, type Label } from "./labels.ts";
import { noLabelsYet, settingsPath } from "./wording.ts";
import type { ComposeInit } from "./Compose.tsx";
import { fmtShortDate, fmtTime } from "./format.ts";
import { INBOX_TABS, decide, decidedText, loadScreener, splitLastKnown, undecide, useSplitInbox, type Decision, type InboxTab, type ScreenerView, type Waiting } from "./screener.ts";
import { unsubscribeRow } from "./unsubscribe.ts";
import { useActions, useHints } from "./commands.ts";
import { withHint } from "./shortcuts.ts";
import { mailActs, menuAt } from "./mailActs.ts";
import { secondClick, type RowClick } from "./listInput.ts";
import { openMessageWindow, ownWindows } from "./popout.ts";
import { listWaitsForSplit } from "./splitStore.ts";
import { useVips, vipMenuItem, VIP_FOLDER } from "./vips.tsx";
import { fmtNumber, serverText, t, tn, tNode, useLang } from "./i18n.ts";
import { locale } from "./format.ts";
import { BULK, MESSAGE, startMailDrag } from "./mailDrag.ts";

const PAGE = 50;
const LATER_PAGE = 150;
/** Run `fn` when the browser has nothing else to do (soon at the latest); returns a cancel function. */
const whenIdle = (fn: () => void) => {
  const w = window as any;
  if (w.requestIdleCallback) { const h = w.requestIdleCallback(fn, { timeout: 2000 }); return () => w.cancelIdleCallback(h); }
  const tm = setTimeout(fn, 300); return () => clearTimeout(tm);
};
/**
 * Lists scrolled further than their first page, kept for this session: going back to a folder shows (and keeps) what was
 * loaded, and the fresh first page is merged in at the top, instead of fetching the later pages again. Bounded: a few lists.
 */
const MAX_LISTS = 8, MAX_LIST_ROWS = 1000;
/** The split inbox's tab last shown, kept for coming back to the Inbox in this session. */
let lastTab: InboxTab = "important";
const lists = new Map<string, { items: MessageItem[]; next: ListPage["next"] }>();
const keepList = (path: string, items: MessageItem[], next: ListPage["next"]) => {
  lists.delete(path);
  if (items.length <= PAGE) return;
  lists.set(path, { items: items.slice(0, MAX_LIST_ROWS), next: items.length > MAX_LIST_ROWS ? null : next });
  for (const k of lists.keys()) { if (lists.size <= MAX_LISTS) break; lists.delete(k); }
};

/** Checkbox that can show the indeterminate ("some selected") state. */
function TriCheck({ state, onChange }: { state: "none" | "some" | "all"; onChange: () => void }) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => { if (ref.current) ref.current.indeterminate = state === "some"; }, [state]);
  return <input ref={ref} type="checkbox" aria-label={t("Select all")} checked={state === "all"} onChange={onChange} />;
}

interface Selection { key: string; messageId: string; threadId: string | null; item: MessageItem }
/** A function that keeps one identity but always runs the latest `fn` (props for memoized children). */
function useStableFn<A extends unknown[], R>(fn: (...a: A) => R) { const r = useRef(fn); r.current = fn; return useCallback((...a: A) => r.current(...a), []); }
/** Whether a row would look and act the same: every field equal (lists item by item). */
const sameItem = (a: MessageItem, b: MessageItem) => {
  const ka = Object.keys(a) as (keyof MessageItem)[];
  if (ka.length !== Object.keys(b).length) return false;
  return ka.every((k) => { const x = a[k], y = b[k]; return x === y || (Array.isArray(x) && Array.isArray(y) && x.length === y.length && x.every((v, i) => v === y[i])); });
};
/** `fresh`, keeping each unchanged item (and the whole list, when nothing changed) as the object already on screen, so memoized rows and the reader skip redrawing. */
const reconcile = (cur: MessageItem[], fresh: MessageItem[]) => {
  const old = new Map(cur.map((i) => [i.id, i]));
  let same = cur.length === fresh.length;
  const out = fresh.map((i, n) => { const o = old.get(i.id); const r = o && sameItem(o, i) ? o : i; if (r !== cur[n]) same = false; return r; });
  return same ? cur : out;
};

/**
 * Put a fresh first page on top of what is shown: everything newer than its oldest row must be in it (otherwise it is gone);
 * older rows stay. (Other orders: only the rows already there are updated.)
 */
const mergeHead = (cur: MessageItem[], p: ListPage, keyOf: (i: MessageItem) => string, newestFirst: boolean) => {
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

/** What a row's controls do: MailView's latest handlers behind one object that never changes, so rows can be memoized. */
interface RowFns {
  open: (e: React.MouseEvent, index: number) => void; toggle: (index: number, shift: boolean) => void; context: (e: React.MouseEvent, m: MessageItem, key: string) => void;
  hover: (m: MessageItem) => void; leave: () => void; drag: (e: React.DragEvent, m: MessageItem, key: string) => void;
  /** The Newsletters tab's Unsubscribe. */
  unsubscribe: (m: MessageItem) => void;
}
/** How the rows look: MailView's layout settings, one object per combination (so rows stay memoized). */
interface RowLook { layout: ListLayout; pictures: boolean; previewLines: 1 | 2; /** rows offer Unsubscribe (the Newsletters tab) */ unsub: boolean;
  /** the Table layout: its columns shown, in order */ cols: ColId[];
  /** the other layouts: what a row shows besides sender, subject and date */ show: Record<ShowField, boolean>;
  /** the folder's own account's name, for rows whose list does not say (a folder of one account) */ account: string;
  /** Sent or Drafts (not a search of every folder): rows show who the mail went to, and the Table's From column is headed To */ sent: boolean;
  /** the Sent and Drafts folders: a row that names its folder (search, unified and smart lists) shows its recipients when it is in one */ sentFolders: ReadonlySet<string> }
const GROUP_HEAD = 30;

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

/** One list row. Memo: scrolling only moves rows (start), and a refresh that changed nothing keeps the same item objects. */
const MessageRow = memo(function MessageRow({ m, index, rowKey, start, height, many, isChecked, anyChecked, ctx, active, showFolder, showAccount, allLabels, look, fns }: {
  m: MessageItem; index: number; rowKey: string; start: number; height: number; many: boolean; isChecked: boolean; anyChecked: boolean; ctx: boolean; active: boolean;
  showFolder: boolean; showAccount: boolean; allLabels: Label[]; look: RowLook; fns: RowFns;
}) {
  usePref("dateStyle"); // the date column follows the setting
  useLang();
  const table = look.layout === "table";
  // your own mail (Sent, Drafts): who it went to, in place of the sender
  const toSide = !many && (m.folderId ? look.sentFolders.has(m.folderId) : look.sent);
  const to = toSide ? recipientsText(m) : "";
  const who = many ? (m.names ?? []).slice(0, 3).join(", ") : !toSide ? m.fromName || m.fromAddr : !to ? t("(no recipients)") : table && look.sent ? to : t("To: {who}", { who: to });
  const pic = many ? { name: who, address: who } : toSide ? { name: m.toList?.[0]?.name ?? "", address: m.toList?.[0]?.address ?? "" } : { name: m.fromName, address: m.fromAddr };
  const chips = !table && !look.show.labels ? null : (m.labels ?? []).slice(0, table || look.layout === "compact" ? 1 : 2).map((slug) => { const l = allLabels.find((x) => x.slug === slug); return <span key={slug} className="label-chip" style={labelChipStyle(l)}>{l?.name ?? slug}</span>; });
  // in the table, a folder or account with a column of its own is not repeated among the labels
  const folderChip = showFolder && !(table && look.cols.includes("folder")), accountChip = (showAccount || (!table && look.show.account)) && !(table && look.cols.includes("account"));
  const accountName = m.accountName || look.account;
  const places = <>{folderChip && m.folderName && <span className="folder-chip">{/^inbox$/i.test(m.folderName) ? t("Inbox") : m.folderName}</span>}{accountChip && accountName && <span className="folder-chip" title={t("Account")}>{accountName}</span>}</>;
  const unverified = m.unverified && <span className="unverified-tag" title={t("Your mail server could not confirm who sent this message")}>{t("Not verified")}</span>;
  const from = <span className="msg-from">{many && <span className="count" title={tn("{count} message in this conversation", "{count} messages in this conversation", m.count ?? 1)}><Icon name="thread" size={11} />{m.count}</span>}<span>{who}</span>{unverified}</span>;
  const subject = (many ? stripSubject(m.subject) : m.subject) || t("(no subject)");
  return (
    <div className={`msg-row${isChecked ? " checked" : ""}${anyChecked ? " any" : ""}${ctx ? " ctx-target" : ""}`} onContextMenu={(e) => fns.context(e, m, rowKey)}
      style={{ position: "absolute", top: 0, left: 0, width: "100%", height, transform: `translateY(${start}px)` }}>
      {look.pictures && <Avatar className="msg-av" name={pic.name} address={pic.address} />}
      <label className="msg-check" onClick={(e) => e.stopPropagation()}>
        <input type="checkbox" aria-label={m.subject ? t("Select {subject}", { subject: m.subject }) : t("Select message")} checked={isChecked} onChange={() => {}}
          onClick={(e) => { e.stopPropagation(); fns.toggle(index, e.shiftKey); }} />
      </label>
      <button draggable onMouseEnter={() => fns.hover(m)} onMouseLeave={fns.leave} onDragStart={(e) => fns.drag(e, m, rowKey)}
        className={`msg${m.seen ? "" : " unseen"}${active ? " active" : ""}${many ? " thread" : ""}`} onClick={(e) => fns.open(e, index)}>
        {table ? <>
          <span className="tc-icon">{m.flagged && <Icon name="star" size={12} filled className="star-on" title={t("Starred")} />}</span>
          {look.cols.map((id) => {
            switch (id) {
              case "attach": return <span key={id} className="tc-icon">{m.hasAttachments && <Icon name="paperclip" size={12} title={t("Has attachments")} />}</span>;
              case "from": return <Fragment key={id}>{from}</Fragment>;
              case "subject": return <span key={id} className="msg-subject">{m.muted && <Icon name="bellOff" size={12} className="muted-on" title={t("Muted")} />}<span>{subject}</span></span>;
              case "labels": return <span key={id} className="tc-labels">{chips}{places}</span>;
              case "account": return <span key={id} className="tc-text">{accountName}</span>;
              case "folder": return <span key={id} className="tc-text">{m.folderName ?? ""}</span>;
              case "date": return <span key={id} className="msg-date">{fmtDate(m.date)}</span>;
              case "size": return <span key={id} className="tc-size">{m.size ? fmtSize(m.size) : ""}</span>;
            }
          })}
        </> : <>
        <span className="msg-top">
          {from}
          <span className="msg-date">{places}{look.show.size && m.size ? <span className="msg-size">{fmtSize(m.size)}</span> : null}{fmtDate(m.date)}</span>
        </span>
        <span className="msg-subject">
          {m.muted && <Icon name="bellOff" size={12} className="muted-on" title={t("Muted")} />}
          {m.flagged && <Icon name="star" size={12} filled className="star-on" />}
          <span>{subject}</span>
          {look.show.attach && m.hasAttachments && <Icon name="paperclip" size={12} title={t("Has attachments")} />}
          {chips}
        </span>
        {look.layout === "preview" && <span className="msg-preview" style={{ WebkitLineClamp: look.previewLines }}>{m.preview}</span>}
        </>}
      </button>
      {look.unsub && <button className="btn sm row-unsub" title={t("Stop getting mail from {who}", { who: m.fromName || m.fromAddr })} onClick={(e) => { e.stopPropagation(); fns.unsubscribe(m); }}>{t("Unsubscribe")}</button>}
    </div>
  );
});

/** The virtualized rows. Its own component, so scrolling redraws only this (and only rows that came into view), not MailView and the reader. */
const MessageList = memo(function MessageList({ items, keyOf, rowHeight, scroller, scrollTo, loadMore, hasNext, checked, wholeFolder, ctxKey, activeKey, threadMode, showFolder, showAccount, allLabels, look, grouped, fns }: {
  items: MessageItem[]; keyOf: (i: MessageItem) => string; rowHeight: number; scroller: React.RefObject<HTMLDivElement | null>;
  /** Set here: scrolls the row of `items[index]` into view. */
  scrollTo: React.RefObject<((index: number) => void) | null>;
  loadMore: () => void; hasNext: boolean; checked: Set<string>; wholeFolder: boolean; ctxKey: string | null; activeKey: string | undefined; threadMode: boolean;
  showFolder: boolean; showAccount: boolean; allLabels: Label[]; look: RowLook; grouped: boolean; fns: RowFns;
}) {
  const lang = useLang();
  // with date headings: the list is headings and rows (`index` into items); without, rows only
  const entries = useMemo(() => {
    if (!grouped) return null;
    const out: ({ head: string } | { index: number })[] = [];
    let last: string | null = null;
    items.forEach((m, index) => { const g = dateGroup(m.date); if (g !== last) { out.push({ head: g }); last = g; } out.push({ index }); });
    return out;
  }, [items, grouped, lang]);
  const rowOf = useMemo(() => entries && new Map(entries.flatMap((e, i) => ("index" in e ? [[e.index, i] as const] : []))), [entries]);
  // (no flushSync: a new visible range is drawn with the next frame instead of synchronously inside the scroll event)
  const virt = useVirtualizer({ count: entries ? entries.length : items.length, getScrollElement: () => scroller.current,
    estimateSize: (i) => (entries && "head" in entries[i]! ? GROUP_HEAD : rowHeight), overscan: 8, useFlushSync: false });
  scrollTo.current = (index) => virt.scrollToIndex(rowOf ? rowOf.get(index) ?? index : index, { align: "auto" });
  useEffect(() => { virt.measure(); }, [rowHeight, entries]);
  const vItems = virt.getVirtualItems();
  const lastIndex = vItems[vItems.length - 1]?.index ?? -1;
  const count = entries ? entries.length : items.length;
  useEffect(() => { if (lastIndex >= 0 && lastIndex >= count - 10) loadMore(); }, [lastIndex, count, loadMore]);
  // with only the first page there: read one more page ahead once the browser is idle (not competing with opening a message)
  useEffect(() => (items.length > 0 && items.length <= PAGE && hasNext ? whenIdle(loadMore) : undefined), [items.length, hasNext, loadMore]);
  const anyChecked = checked.size > 0 || wholeFolder;
  return (
    <div style={{ height: virt.getTotalSize(), position: "relative" }}>
      {vItems.map((v) => {
        const e = entries?.[v.index];
        if (e && "head" in e) return <div key={`h${v.index}`} className="list-group" role="heading" aria-level={3} style={{ transform: `translateY(${v.start}px)`, height: GROUP_HEAD }}>{e.head}</div>;
        const index = e ? e.index : v.index;
        const m = items[index]!;
        const key = keyOf(m);
        return <MessageRow key={key} m={m} index={index} rowKey={key} start={v.start} height={rowHeight} many={threadMode && (m.count ?? 1) > 1} isChecked={wholeFolder || checked.has(key)} anyChecked={anyChecked}
          ctx={ctxKey === key} active={activeKey === key} showFolder={showFolder} showAccount={showAccount} allLabels={allLabels} look={look} fns={fns} />;
      })}
    </div>
  );
});

/** The Screener: one row per person writing to you for the first time, with their newest message, and the decision. */
function ScreenerList({ senders, activeId, onOpen, onDecide }: {
  senders: Waiting[] | null; activeId?: string; onOpen: (w: Waiting) => void; onDecide: (w: Waiting, d: Decision) => void;
}) {
  if (!senders) return <div role="status" aria-label={t("Loading the Screener")}>{Array.from({ length: 4 }, (_, i) => <div key={i} className="skeleton-row" />)}</div>;
  if (!senders.length) {
    return (
      <div className="list-empty">
        <EmptyState icon="inbox" title={t("Nobody waiting")} text={t("People who write to you for the first time wait here until you let them into your inbox.")} />
      </div>
    );
  }
  return (
    <ul className="screener-list" aria-label={t("Senders waiting in the Screener")}>
      {senders.map((w) => (
        <li key={w.address} className={`screener-row${activeId === w.messageId ? " active" : ""}`}>
          <Avatar className="msg-av" name={w.name} address={w.address} />
          <button className={`screener-main${w.unread ? " unseen" : ""}`} onClick={() => onOpen(w)} title={t("Read their newest message")}>
            <span className="screener-who"><b>{w.name || w.address}</b>{w.name && <span className="hint">{w.address}</span>}</span>
            <span className="screener-subject">{w.subject || t("(no subject)")}{w.count > 1 && <span className="hint"> · {tn("{count} message", "{count} messages", w.count)}</span>}</span>
            <span className="screener-date">{fmtDate(w.date)}</span>
          </button>
          <div className="screener-ask">
            <span className="hint">{t("First time writing to you. Let them into your inbox?")}</span>
            <span className="row">
              <button className="btn sm primary" onClick={() => onDecide(w, "yes")} title={t("Their mail goes to Important from now on")}>{t("Yes")}</button>
              <button className="btn sm" onClick={() => onDecide(w, "newsletter")} title={t("Their mail goes to Newsletters from now on")}>{t("Newsletter")}</button>
              <button className="btn sm danger" onClick={() => onDecide(w, "no")} title={t("Their mail goes to Junk, now and from now on")}>{t("No")}</button>
            </span>
          </div>
        </li>
      ))}
    </ul>
  );
}

/** Memo: App passes stable props (callbacks, the search object), so its other state changes do not redraw the list and reader. */
export const MailView = memo(MailViewImpl);
function MailViewImpl({ folder, folders, accounts, search, onFolderUpdate, onUnseen, onCompose, focus, onFocused, rechecking = false, tools }: {
  /** The header's place for the view's Refresh (the same place in Calendar and Contacts). */
  tools?: HTMLElement | null;
  /** Checking again after the tab was left alone: a sync error from before is not shown meanwhile. */
  rechecking?: boolean;
  focus?: MessageItem & { folderId: string } | null; onFocused?: () => void; folder: Folder; folders: Folder[]; accounts: AccountSummary[]; search?: SearchState; onFolderUpdate: () => void; onCompose: (i: ComposeInit) => void;
  /** A message was read or marked unread here: change that folder's unread count at once. */
  onUnseen?: (folderId: string, delta: number) => void;
}) {
  useLang(); // memo: redraw when the language changes
  const hint = useHints();
  const toast = useToast();
  const dialog = useDialog();
  const ctxMenu = useContextMenu();
  const [ctxKey, setCtxKey] = useState<string | null>(null);
  const [sourceId, setSourceId] = useState<string | null>(null);
  const vips = useVips();
  const [filterFrom, setFilterFrom] = useState<string | null>(null); // "Make a filter from this message"
  const isUnified = acrossAccounts(folder.id); // every account's inbox (or a smart folder, or VIPs' mail: vips.tsx) in one list
  // the split inbox: an Inbox (or All inboxes) shown as tabs by the kind of mail, with the Screener (screener.ts)
  const [split, setSplit, splitKnown] = useSplitInbox();
  const isInbox = folder.specialUse === "\\Inbox" && !isShared(folder);
  const tabbed = split && isInbox && !search;
  const [tab, setTabState] = useState<InboxTab>(lastTab);
  const setTab = (next: InboxTab) => { lastTab = next; setTabState(next); };
  const category = tabbed ? tab : undefined;
  // not known yet whether the Inbox is split, and it was last time: wait for the tabs instead of showing all mail for a moment
  const waitSplit = listWaitsForSplit(splitKnown, splitLastKnown(), isInbox, !!search);
  // no message list to load: waiting for the tabs, or the Screener (its own list of senders)
  const noList = waitSplit || category === "screener";
  const [screener, setScreener] = useState<ScreenerView | null>(null);
  const screenerGen = useRef(0);
  const reloadScreener = useStableFn(() => {
    if (!tabbed) return;
    const g = ++screenerGen.current;
    loadScreener(isUnified ? undefined : folder.accountId).then((v) => { if (g === screenerGen.current) setScreener(v); }).catch(() => {});
  });
  useEffect(() => { setScreener(null); reloadScreener(); }, [folder.id, tabbed]);
  const [hintDone, setHintDone] = usePref("splitHintDone");
  const { labels: allLabels } = useLabels(folder.accountId);
  const [pickRows, setPickRows] = useState<MessageItem[] | null>(null);
  const [layout, setLayout] = usePref("listLayout");
  const [picturesPref, setPictures] = usePref("listPictures");
  const [groupPref, setGroupPref] = usePref("listGroupDates");
  const [previewLines] = usePref("listPreviewLines");
  const [pane, setPane] = usePref("readingPane");
  const pictures = picturesPref && (layout === "comfortable" || layout === "preview");
  const unsub = category === "newsletters";
  const [colsRaw, setColsRaw] = usePref("listColumns");
  const [showRaw, setShowRaw] = usePref("listShow");
  const cols = useMemo(() => parseCols(colsRaw), [colsRaw]);
  const setCols = (c: TableCols) => setColsRaw(stringifyCols(c));
  const showAll = useMemo(() => parseShow(showRaw), [showRaw]);
  const show = layout === "table" ? DEFAULT_SHOW.comfortable : showAll[layout];
  const setShow = (f: ShowField, on: boolean) => { if (layout !== "table") setShowRaw(JSON.stringify({ ...showAll, [layout]: { ...showAll[layout], [f]: on } })); };
  const shownKey = shownCols(cols).join(",");
  const showKey = SHOW_FIELDS.map((f) => (show[f.id] ? 1 : 0)).join("");
  // (keyed by strings, so a new parse of the same prefs keeps the rows memoized)
  const ownAccount = accounts.find((a) => a.id === folder.accountId)?.name ?? "";
  const sent = showsRecipients(folder.specialUse) && search?.scope !== "all";
  const sentKey = folders.filter((f) => showsRecipients(f.specialUse)).map((f) => f.id).join(",");
  const look = useMemo<RowLook>(() => ({ layout, pictures, previewLines, unsub, cols: shownKey.split(",") as ColId[], show, account: ownAccount, sent, sentFolders: new Set(sentKey.split(",")) }),
    [layout, pictures, previewLines, unsub, shownKey, showKey, ownAccount, sent, sentKey]);
  const [colsMenu, setColsMenu] = useState<{ x: number; y: number } | null>(null);
  const ROW = layout === "compact" ? 34 : layout === "table" ? 32 : layout === "preview" ? (previewLines === 1 ? 84 : 102) : pictures ? 68 : 52;
  const [items, setItems] = useState<MessageItem[]>([]);
  const [next, setNext] = useState<ListPage["next"]>(null);
  const [loading, setLoading] = useState(false);
  const [ready, setReady] = useState(false);
  const [filter, setFilter] = useState<FilterKey>("all");
  const [sort, setSortState] = useState<SortKey>(() => (localStorage.getItem("ncmail.sort") as SortKey) || "date_desc");
  const setSort = (s: SortKey) => { localStorage.setItem("ncmail.sort", s); setSortState(s); };
  const [threadPref, setThreadPref] = usePref("threads");
  const dated = sort === "date_desc" || sort === "date_asc";
  const threadMode = threadPref && !search && dated && !isUnified; // search results, other orders and the unified inbox list individual messages
  const grouped = groupPref && (dated || !!search); // search results come newest first
  const wantPreview = layout === "preview" && !search && !isUnified; // (the text index feeds a folder's own list)
  const searchKey = search ? `${search.q}|${search.scope}|${search.text}` : "";
  const [meta, setMeta] = useState<{ total: number; capped: boolean; partial: boolean; notes: string[]; index?: { enabled: boolean; indexed: number; total: number }; pulling?: boolean } | null>(null);
  const indexOn = !!accounts.find((a) => a.id === folder.accountId)?.indexBodies;
  const [searchBusy, setSearchBusy] = useState(false);

  // ---- bulk selection ----
  const [checked, setChecked] = useState<Set<string>>(new Set()); // row keys
  const [wholeFolder, setWholeFolder] = useState(false);           // "all N messages in this folder"
  const [bulkBusy, setBulkBusy] = useState(false);
  const [reloadTick, setReloadTick] = useState(0);
  const anchor = useRef<number | null>(null);
  const [selection, setSelection] = useState<Selection | null>(null);
  const [syncing, setSyncing] = useState(false);
  // cut off from the mail server: say so, with when the copy was made, instead of "syncing…"
  const reach = useReach(folder.accountId, accounts.map((a) => a.id));
  const pending = usePendingChanges();
  const asOf = folder.lastSyncedAt ? (new Date(folder.lastSyncedAt).toDateString() === new Date().toDateString() ? fmtTime(new Date(folder.lastSyncedAt)) : `${fmtShortDate(new Date(folder.lastSyncedAt))} ${fmtTime(new Date(folder.lastSyncedAt))}`) : "";
  const scroller = useRef<HTMLDivElement>(null);
  const gen = useRef(0); // guards against stale responses after switching folder/filter

  // In conversation mode a row stands for a whole thread; its newest message can change, the thread does not.
  const keyOf = useCallback((i: MessageItem) => (threadMode && i.threadId ? `t${i.threadId}` : `m${i.id}`), [threadMode]);
  /** What opening this row in the reader looks like (a conversation row with more than one message opens as a conversation). */
  const selectionOf = (m: MessageItem): Selection => ({ key: keyOf(m), messageId: m.id, threadId: threadMode && (m.count ?? 1) > 1 ? m.threadId ?? null : null, item: m });

  // The first page is small (fastest first paint); later pages are bigger, so fast scrolling needs fewer round trips.
  const query = (cursor?: ListPage["next"], limit = PAGE) => {
    if (search) {
      return `/accounts/${folder.accountId}/search?q=${encodeURIComponent(search.q)}&scope=${search.scope}&folderId=${folder.id}${search.text ? "&text=1" : ""}&limit=${limit}` +
        (cursor ? `&beforeDate=${encodeURIComponent(cursor.date)}&beforeId=${cursor.id}` : "");
    }
    return `${folder.id === VIP_FOLDER ? "/vips" : isUnified ? "/unified" : `/folders/${folder.id}`}/messages?limit=${limit}${filter !== "all" ? `&filter=${filter}` : ""}${sort !== "date_desc" ? `&sort=${sort}` : ""}${threadMode ? "&threads=1" : ""}${wantPreview ? "&preview=1" : ""}${category ? `&category=${category}` : ""}${smartScope(folder.id) ? `&scope=${smartScope(folder.id)}` : ""}` +
      (cursor ? `&cursor=${encodeURIComponent(JSON.stringify({ v: cursor.v ?? cursor.date, id: cursor.id }))}` : "");
  };

  const firstPath = listPath(folder.id, { filter, sort, threads: threadMode, preview: wantPreview, category });
  const hoverTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  // Warm what a click would open, once the pointer rests on a row for a moment.
  const prefetchSoon = (m: MessageItem) => {
    clearTimeout(hoverTimer.current);
    hoverTimer.current = setTimeout(() => {
      prefetch(`/messages/${m.id}`);
      if (threadMode && m.threadId) prefetch(`/threads/${m.threadId}?folderId=${folder.id}`);
    }, 120);
  };

  // Reload when folder/filter/mode changes; kick off a background sync. A list seen before appears instantly from the cache.
  // Search: one request at a time (a newer query cancels the one still running); the results on screen stay until new ones arrive.
  const searchReq = useRef<AbortController | null>(null);
  const showingResults = useRef(false);
  const runSearch = useRef(() => {});
  runSearch.current = () => {
    searchReq.current?.abort();
    const ac = new AbortController(); searchReq.current = ac;
    const g = gen.current;
    setSearchBusy(true);
    api<ListPage>(query(), { signal: ac.signal }).then((p) => {
      if (g !== gen.current || ac.signal.aborted) return;
      setItems((cur) => reconcile(cur, p.items)); setNext(p.next); setReady(true);
      setMeta({ total: p.total ?? p.items.length, capped: !!p.capped, partial: !!p.partial, notes: p.notes ?? [], index: p.index, pulling: !!p.pulling });
    }).catch((e) => {
      if (g !== gen.current || ac.signal.aborted) return;
      setItems([]); setNext(null); setReady(true); setMeta({ total: 0, capped: false, partial: false, notes: [e.message] });
    }).finally(() => { if (searchReq.current === ac) { searchReq.current = null; setSearchBusy(false); } });
  };
  useEffect(() => () => searchReq.current?.abort(), []);

  const lastTick = useRef(reloadTick);
  useEffect(() => {
    const g = ++gen.current;
    searchReq.current?.abort(); searchReq.current = null;
    const keep = !!search && showingResults.current; // another query: the old results stay (dimmed) until the new ones arrive
    showingResults.current = !!search;
    const reloaded = lastTick.current !== reloadTick; lastTick.current = reloadTick;
    if (reloaded) lists.delete(firstPath); // (after a change to many messages the later pages are not trusted)
    const newestFirst = sort === "date_desc";
    const kept = search || !newestFirst ? undefined : lists.get(firstPath);
    const cached = search ? undefined : kept ?? peek<ListPage>(firstPath);
    if (keep) setNext(null); // (no "load more" of the old query meanwhile)
    else { setItems(cached?.items ?? []); setNext(cached?.next ?? null); setMeta(null); setReady(!!cached); }
    setSelection(null); setChecked(new Set()); setWholeFolder(false); anchor.current = null;
    if (noList) {
      setItems([]); setNext(null); setReady(!waitSplit); setSyncing(false);
      if (!waitSplit && !isUnified) api(`/folders/${folder.id}/sync?ifStale=1`, { method: "POST" }).catch(() => {});
      return;
    }
    if (search) {
      setSyncing(false);
      runSearch.current();
      return;
    }
    setSearchBusy(false); setSyncing(!isUnified);
    // (the server skips this when the folder was synced moments ago, or is an inbox its IDLE connection keeps up to date)
    if (!isUnified) api(`/folders/${folder.id}/sync?ifStale=1`, { method: "POST" }).catch(() => {});
    cload<ListPage>(firstPath).then((p) => {
      if (g !== gen.current) return;
      // a list kept from before keeps its later pages (and where to go on from) below the fresh first page
      if (kept && p.next) setItems((cur) => mergeHead(cur, p, keyOf, true)); else { setItems((cur) => reconcile(cur, p.items)); setNext(p.next); }
      setReady(true);
    }).catch(() => g === gen.current && setReady(true));
  }, [folder.id, filter, sort, threadMode, searchKey, reloadTick, category, noList]);

  // Refresh the head of the list. Also reconciles server-side removals (moved/deleted/replaced drafts):
  // everything newer than the oldest refreshed item must be in the refreshed page, otherwise it is gone.
  const refreshRef = useRef<() => Promise<void>>(async () => {});
  refreshRef.current = async () => {
    if (search) return; // results are a snapshot of the query
    reloadScreener();
    if (noList) return;
    const g = gen.current;
    const [f, p] = await Promise.all([isUnified ? Promise.resolve({ syncing: false } as Folder) : api<Folder>(`/folders/${folder.id}`), cload<ListPage>(firstPath)]).catch(() => [null, null] as const);
    if (!f || !p || g !== gen.current) return;
    setSyncing(f.syncing);
    // (the folder list is reloaded by App on the same server event; a sync that ended without changes sends none, so the
    // folder list is asked here then, for its counts and spinner)
    if (wasSyncing.current && !f.syncing) onFolderUpdate();
    wasSyncing.current = f.syncing;
    // (nothing changed, as on most refreshes: the same list and item objects, so nothing redraws)
    // other orders: update what is on screen; new mail appears on the next reload
    setItems((cur) => mergeHead(cur, p, keyOf, sort === "date_desc"));
  };
  const wasSyncing = useRef(false);
  // Polling is the fallback: while live updates flow, only a running sync is watched; nothing while the tab is hidden.
  useEffect(() => {
    const t = setInterval(() => {
      if (document.hidden || (liveEvents.open && !syncing)) return;
      refreshRef.current();
      if (!liveEvents.open && !syncing) onFolderUpdate();
    }, syncing ? 2000 : 30000);
    const onVisible = () => { if (!document.hidden && !liveEvents.open) refreshRef.current(); }; // (missed polls while hidden)
    document.addEventListener("visibilitychange", onVisible);
    return () => { clearInterval(t); document.removeEventListener("visibilitychange", onVisible); };
  }, [folder.id, filter, sort, threadMode, syncing, searchKey, category]);
  // the list as loaded so far is kept for coming back to this folder
  useEffect(() => { if (!search && sort === "date_desc" && ready) keepList(firstPath, items, next); }, [items, next]);
  useEffect(() => {
    const onRefresh = () => refreshRef.current();
    const onMoved = (e: Event) => {
      const id = (e as CustomEvent<string>).detail;
      setItems((cur) => cur.filter((i) => i.id !== id));
      setSelection((s) => (s && s.messageId === id ? null : s));
    };
    const onBulkMoved = () => { clearSel(); setSelection(null); setReloadTick((t) => t + 1); };
    window.addEventListener("brevduva:refresh", onRefresh);
    window.addEventListener("brevduva:moved", onMoved);
    window.addEventListener("brevduva:bulkmoved", onBulkMoved);
    return () => { window.removeEventListener("brevduva:refresh", onRefresh); window.removeEventListener("brevduva:moved", onMoved); window.removeEventListener("brevduva:bulkmoved", onBulkMoved); };
  }, []);

  // The server finished looking for older mail for a search: ask again if it is the one on screen and it was still waiting for that.
  const pullLive = useRef({ search, folder, pulling: false });
  pullLive.current = { search, folder, pulling: !!meta?.pulling };
  useEffect(() => {
    const onDone = (e: Event) => {
      const d = (e as CustomEvent<{ accountId: string; q: string; folderId?: string; text: boolean }>).detail;
      const { search: s, folder: f, pulling } = pullLive.current;
      if (!s || d.accountId !== f.accountId || d.q !== s.q || d.text !== s.text || (d.folderId ?? null) !== (s.scope === "folder" ? f.id : null)) return;
      // (a request on its way may have read the list before the pull ended; a server text search waits for the pull itself)
      if (pulling || (searchReq.current && !s.text)) runSearch.current();
    };
    window.addEventListener("brevduva:search-done", onDone);
    return () => window.removeEventListener("brevduva:search-done", onDone);
  }, []);
  // (and without live updates, look again now and then until it is done)
  useEffect(() => {
    if (!meta?.pulling) return;
    const t = setTimeout(() => runSearch.current(), 15_000);
    return () => clearTimeout(t);
  }, [meta]);

  // Ask the mail server for anything new in this folder now, then reload the list.
  const [refreshing, setRefreshing] = useState(false);
  const refreshNow = async () => {
    setRefreshing(true);
    try {
      api(`/accounts/${folder.accountId}/calendar/sync`, { method: "POST" }).catch(() => {}); // pick up answers given in the calendar
      if (isUnified) await Promise.all(folders.filter((f) => f.specialUse === "\\Inbox").map((f) => api(`/folders/${f.id}/sync`, { method: "POST" }).catch(() => {})));
      else await api(`/folders/${folder.id}/sync`, { method: "POST" }).catch(() => {});
      await new Promise((r) => setTimeout(r, 400));
      for (let i = 0; i < 20 && !isUnified; i++) { const f = await api<Folder>(`/folders/${folder.id}`).catch(() => null); if (!f?.syncing) break; await new Promise((r) => setTimeout(r, 400)); }
      await refreshRef.current();
      window.dispatchEvent(new Event("brevduva:refresh-folders"));
      onFolderUpdate();
    } finally { setRefreshing(false); }
  };

  // Older mail that the first sync left on the server (it is searched there already; this brings it into the list).
  const [loadingOlder, setLoadingOlder] = useState(false);
  const loadOlderMail = async (count: number | "all") => {
    setLoadingOlder(true);
    try {
      const r = await api<{ added: number }>(`/folders/${folder.id}/sync-older`, { method: "POST", body: JSON.stringify({ count }) });
      toast({ kind: "success", message: tn("Loaded {count} older message", "Loaded {count} older messages", r.added) });
      onFolderUpdate(); setReloadTick((t) => t + 1);
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
    setLoadingOlder(false);
  };

  const loadMore = useCallback(async () => {
    if (!next || loading) return;
    setLoading(true);
    const g = gen.current;
    const p = await api<ListPage>(query(next, LATER_PAGE)).catch(() => null);
    if (p && g === gen.current) { setItems((cur) => [...cur, ...p.items]); setNext(p.next); }
    setLoading(false);
  }, [next, loading, folder.id, filter, sort, threadMode, searchKey, category]);

  const scrollToRow = useRef<((index: number) => void) | null>(null); // (MessageList's)
  // opened from a link (a Nextcloud search result): select that message once its folder is showing
  useEffect(() => {
    if (focus && String(focus.folderId) === String(folder.id)) { setSelection({ key: keyOf(focus), messageId: focus.id, threadId: null, item: focus }); onFocused?.(); }
  }, [focus, folder.id]);

  // Changes made in the reader. In conversation mode the row's counts depend on the whole thread, so re-query.
  // (read state: the folder's count is changed at once by unseenLocal; the server's next event confirms it)
  const patchLocal = useStableFn((id: string, p: { seen?: boolean; flagged?: boolean }) => {
    setItems((cur) => cur.map((i) => (i.id === id && !threadMode ? { ...i, ...p } : i)));
    if (threadMode && Object.keys(p).some((k) => k !== "seen")) setTimeout(() => refreshRef.current(), 300);
  });
  const unseenLocal = useStableFn((folderId: string, delta: number) => {
    onUnseen?.(folderId, delta);
    // a conversation row counts its unread messages: the open one is the row that changed
    const key = selection?.key;
    if (threadMode && key) setItems((cur) => cur.map((i) => {
      if (keyOf(i) !== key) return i;
      const unseenCount = Math.max(0, (i.unseenCount ?? (i.seen ? 0 : 1)) + delta);
      return { ...i, unseenCount, seen: unseenCount === 0 };
    }));
  });
  const removeLocal = useStableFn((id: string) => {
    // a conversation row survives while it still has other messages; a single message's row goes
    const goes = (i: MessageItem) => i.id === id && !(threadMode && (i.count ?? 1) > 1);
    const open = selection && !selection.threadId && selection.messageId === id ? selection.key : null;
    const nx = nextAfter(items, keyOf, open, new Set(items.filter(goes).map(keyOf)));
    setItems((cur) => cur.filter((i) => !goes(i)));
    // the message that was removed is no longer shown: the next one in the list opens instead
    // (a whole conversation closes itself when its last message goes: readerEmpty)
    setSelection((s) => (s && !s.threadId && s.messageId === id ? (nx ? selectionOf(nx) : null) : s));
    if (threadMode) setTimeout(() => refreshRef.current(), 300);
    onFolderUpdate();
  });

  // Diagnostics: performance.getEntriesByType("mark") shows when the first list was painted.
  useEffect(() => { if (items.length && !performance.getEntriesByName("brevduva:first-list").length) performance.mark("brevduva:first-list"); }, [items.length]);

  // (the Screener shows no message rows: nothing there can be checked)
  const anyChecked = !noList && (checked.size > 0 || wholeFolder);
  const selectedItems = useMemo(() => items.filter((i) => checked.has(keyOf(i))), [items, checked, keyOf]);
  const canWhole = !search && !isUnified && !category && (filter === "all" || filter === "unread");
  const wholeCount = filter === "unread" ? folder.unseen : folder.total;
  const selectedCount = wholeFolder ? wholeCount : checked.size;
  const allLoaded = items.length > 0 && items.every((i) => checked.has(keyOf(i)));
  const archiveFor = (accountId: string) => folders.find((f) => f.specialUse === "\\Archive" && f.accountId === accountId);
  const archive = isUnified ? archiveFor(folders.find((f) => f.specialUse === "\\Inbox")?.accountId ?? "") : archiveFor(folder.accountId);
  const hasJunk = !isUnified && folders.some((f) => f.specialUse === "\\Junk" && f.accountId === folder.accountId);
  const inJunk = folder.specialUse === "\\Junk";
  const inTrash = folder.specialUse === "\\Trash";
  // in a folder someone shared with you, only what the server allows
  const mayRemove = can(folder, "te"), mayFlag = can(folder, "w"), maySeen = can(folder, "s");
  // muting is for conversations people write to you in, not for drafts or what is already thrown away
  const mayMute = !["\\Drafts", "\\Trash", "\\Junk"].includes(folder.specialUse ?? "");
  const rangeCursor = useRef<number | null>(null); // the moving end of a Shift+arrow selection
  const clearSel = () => { setChecked(new Set()); setWholeFolder(false); anchor.current = null; rangeCursor.current = null; };
  const selectAllLoaded = () => { setChecked(new Set(items.map(keyOf))); setWholeFolder(false); };
  const targets = useMemo(() => sortFolders(folders.filter((f) => f.selectable && f.accountId === folder.accountId && can(f, "i"))), [folders, folder.accountId]);

  // Click toggles one row; shift-click selects the range from the last clicked row.
  const toggleRow = (index: number, shift: boolean) => {
    setWholeFolder(false);
    const from = anchor.current; // read now: the updater below runs later, after the anchor has moved
    setChecked((cur) => {
      const nx = new Set(cur);
      const key = keyOf(items[index]!);
      if (shift && from != null) {
        const [a, b] = [Math.min(from, index), Math.max(from, index)];
        for (let i = a; i <= b; i++) nx.add(keyOf(items[i]!));
      } else if (nx.has(key)) nx.delete(key); else nx.add(key);
      return nx;
    });
    anchor.current = index; rangeCursor.current = index;
  };

  // What a bulk action looks like on a row, so the screen can change before the server has answered.
  const extraLabel = useRef("");
  const rowAfter = (i: MessageItem, action: string): MessageItem =>
    action === "read" ? { ...i, seen: true, unseenCount: 0 } : action === "unread" ? { ...i, seen: false, unseenCount: Math.max(1, i.unseenCount ?? 0) }
    : action === "star" ? { ...i, flagged: true } : action === "unstar" ? { ...i, flagged: false }
    : action === "label" ? { ...i, labels: [...new Set([...(i.labels ?? []), extraLabel.current])] } : action === "unlabel" ? { ...i, labels: (i.labels ?? []).filter((l) => l !== extraLabel.current) } : i;

  /** Run a bulk action on the server, then say what happened, with Undo where it can be undone. */
  const perform = async (body: Record<string, unknown>, action: BulkAction, target?: Folder) => {
    const r = await bulk(body);
    recheckPending();
    const n = r.affected;
    const msg =
      action === "move" ? (target?.specialUse === "\\Archive" ? tn("Archived {count} message", "Archived {count} messages", n) : tn("Moved {count} message to {folder}", "Moved {count} messages to {folder}", n, { folder: target ? folderPath(target) : "" }))
      : action === "copy" ? tn("Copied {count} message to {folder}", "Copied {count} messages to {folder}", n, { folder: target ? folderPath(target) : "" })
      : action === "delete" ? (r.undo ? tn("Moved {count} message to Trash", "Moved {count} messages to Trash", n) : tn("Deleted {count} message forever", "Deleted {count} messages forever", n))
      : action === "spam" ? tn("Reported {count} message as spam", "Reported {count} messages as spam", n) : action === "notspam" ? tn("Moved {count} message to Inbox", "Moved {count} messages to Inbox", n)
      : action === "snooze" ? tn("Snoozed {count} message until {when}", "Snoozed {count} messages until {when}", n, { when: whenLabel(new Date(String(body.until))) }) : "";
    if (msg) {
      const undo = r.undo ? () => undoMove(r.undo!).then(() => { onFolderUpdate(); setReloadTick((t) => t + 1); clearLastUndo(); }).catch((e) => toast({ message: e.message, kind: "error" })) : undefined;
      toast({ message: msg, action: undo ? { label: t("Undo"), run: undo } : undefined });
      if (undo) setLastUndo(undo);
    }
    return r;
  };

  /** In the unified inbox a selection can span accounts, and the server acts on one account at a time: do each account's part in turn. */
  const runBulk = async (action: BulkAction, target?: Folder, rows: MessageItem[] = selectedItems, extra: Record<string, unknown> = {}) => {
    const { __archive, ...rest } = extra as { __archive?: boolean } & Record<string, unknown>;
    if (!isUnified) return runBulkOne(action, __archive ? archive : target, rows, rest);
    const byAccount = new Map<string, MessageItem[]>();
    for (const r of rows) byAccount.set(r.accountId ?? "", [...(byAccount.get(r.accountId ?? "") ?? []), r]);
    for (const [acc, list] of byAccount) { const t = __archive ? archiveFor(acc) : target; if (__archive && !t) continue; await runBulkOne(action, t, list, rest); }
  };
  const runBulkOne = async (action: BulkAction, target?: Folder, rows: MessageItem[] = selectedItems, extra: Record<string, unknown> = {}) => {
    setBulkBusy(true);
    extraLabel.current = String(extra.label ?? "");
    const body: Record<string, unknown> = { action, targetFolderId: target?.id, ...extra };
    const snapshot = items;
    const gone = action === "move" || action === "delete" || action === "spam" || action === "notspam" || action === "snooze";
    const whole = wholeFolder && rows === selectedItems;
    if (whole) Object.assign(body, { scope: "folder", folderId: folder.id, unreadOnly: filter === "unread" });
    else {
      // In conversation mode a row is a whole thread (its messages in this folder); otherwise individual messages.
      body.messageIds = rows.filter((i) => !(threadMode && i.threadId)).map((i) => i.id);
      body.threadIds = rows.filter((i) => threadMode && i.threadId).map((i) => i.threadId);
      if (!isUnified) body.folderId = folder.id;
      // Optimistic: show the result now; the server confirms, or we put the rows back and say why.
      const keys = new Set(rows.map(keyOf));
      setItems((cur) => (gone ? cur.filter((i) => !keys.has(keyOf(i))) : cur.map((i) => (keys.has(keyOf(i)) ? rowAfter(i, action) : i))));
      if (gone) { const nx = nextAfter(items, keyOf, selection?.key, keys); setSelection((s) => (s && keys.has(s.key) ? (nx ? selectionOf(nx) : null) : s)); }
      clearSel();
    }
    try {
      await perform(body, action, target);
      if (whole) { if (gone) setSelection(null); clearSel(); setReloadTick((t) => t + 1); }
      else setTimeout(() => refreshRef.current(), 400);
      onFolderUpdate();
    } catch (e: any) {
      toast({ message: e.message, kind: "error" });
      if (!whole) setItems(snapshot);
    } finally { setBulkBusy(false); }
  };
  /**
   * Delete: straight to Trash with Undo; only deleting forever (in Trash) or a whole folder asks first, always the same way.
   * `rows`: these messages; none: the selection (which may be the whole folder).
   */
  const confirmDelete = async (rows?: MessageItem[]) => {
    const whole = !rows && wholeFolder;
    const n = rows ? rows.length : selectedCount;
    const what = threadMode && !whole ? tn("{count} conversation", "{count} conversations", n) : tn("{count} message", "{count} messages", n);
    const ok = await dialog.confirm(inTrash
      ? { title: t("Delete {what} forever?", { what }), message: t("This cannot be undone."), confirmLabel: t("Delete forever"), danger: true }
      : { title: t("Delete all {what} in {folder}?", { what, folder: folderLabel(folder) }), message: t("They are moved to Trash."), confirmLabel: t("Move to Trash"), danger: true });
    if (ok) runBulk("delete", undefined, rows ?? selectedItems);
  };
  const askDelete = () => { if (inTrash || wholeFolder) confirmDelete(); else runBulk("delete"); };

  /**
   * Mute (or unmute) the conversations of these rows: muting archives them (read, out of the Inbox), and their new mail
   * skips the Inbox from then on. Undo unmutes and moves them back. Each account's part in turn (the unified inbox).
   */
  const muteRows = async (rows: MessageItem[], muted: boolean) => {
    if (!rows.length) return;
    const byAccount = new Map<string, MessageItem[]>();
    for (const r of rows) byAccount.set(acctOf(r), [...(byAccount.get(acctOf(r)) ?? []), r]);
    const keys = new Set(rows.map(keyOf)), snapshot = items;
    const leaves = muted && (isUnified || folder.specialUse === "\\Inbox");
    setItems((cur) => (leaves ? cur.filter((i) => !keys.has(keyOf(i))) : cur.map((i) => (keys.has(keyOf(i)) ? { ...i, muted, ...(muted ? { seen: true, unseenCount: 0 } : {}) } : i))));
    // the open conversation's own copy of its row too, or the reader's Mute/Unmute goes stale
    const markOpen = (m: boolean) => setSelection((s) => (s && keys.has(s.key) ? { ...s, item: { ...s.item, muted: m } } : s));
    if (leaves) { const nx = nextAfter(items, keyOf, selection?.key, keys); setSelection((s) => (s && keys.has(s.key) ? (nx ? selectionOf(nx) : null) : s)); }
    else markOpen(muted);
    if (rows === selectedItems) clearSel();
    try {
      const done: { ids: string[]; undo: string | null }[] = [];
      for (const list of byAccount.values()) {
        const ids = list.map((r) => r.id);
        const r = await muteThreads(ids, muted);
        done.push({ ids, undo: r.undo });
      }
      const one = rows.length === 1, archived = done.some((d) => d.undo);
      const undo = async () => {
        try {
          for (const d of done) { await muteThreads(d.ids, !muted); if (d.undo) await undoMove(d.undo); }
          if (!leaves) markOpen(!muted);
          onFolderUpdate(); setReloadTick((t) => t + 1); clearLastUndo();
        } catch (e: any) { toast({ message: e.message, kind: "error" }); }
      };
      const message = muted
        ? (archived ? (one ? t("Muted the conversation and archived it") : tn("Muted {count} conversation and archived it", "Muted {count} conversations and archived them", rows.length))
          : one ? t("Muted the conversation") : tn("Muted {count} conversation", "Muted {count} conversations", rows.length))
        : one ? t("Unmuted the conversation") : tn("Unmuted {count} conversation", "Unmuted {count} conversations", rows.length);
      toast({ message, action: { label: t("Undo"), run: undo } });
      setLastUndo(undo);
      setTimeout(() => refreshRef.current(), 400);
      onFolderUpdate();
    } catch (e: any) {
      toast({ message: e.message, kind: "error" });
      setItems(snapshot);
      if (!leaves) markOpen(!muted);
    }
  };
  const muteToggle = (rows: MessageItem[]) => muteRows(rows, !rows.every((r) => r.muted));
  const muteItem = (rows: MessageItem[]): MenuItem => {
    const all = rows.length > 0 && rows.every((r) => r.muted);
    const many = rows.length > 1;
    return { label: all ? (many ? t("Unmute conversations") : t("Unmute conversation")) : (many ? t("Mute conversations") : t("Mute conversation")), icon: all ? "bell" : "bellOff", hint: hint("mute"), onClick: () => muteRows(rows, !all) };
  };
  // "Remind me if no reply" on a message you sent
  const followUps = useFollowUps();
  const [pickRemind, setPickRemind] = useState<MessageItem | null>(null);
  const remind = async (r: MessageItem, d: Date) => {
    try { await remindMe(r.id, d); toast({ kind: "success", message: t("Reminder set for {when}. If nobody replies by then, the message comes back to your Inbox.", { when: whenLabel(d) }) }); }
    catch (e: any) { toast({ message: e.message, kind: "error" }); }
  };
  const remindItem = (r: MessageItem): MenuItem => {
    const f = followUpOf(r.id, followUps);
    if (f) return { label: t("Cancel reminder"), icon: "bell", detail: whenLabel(new Date(f.due)), onClick: () => cancelReminder(f.id).then(() => toast({ message: t("Reminder cancelled"), action: { label: t("Undo"), run: () => { remind(r, new Date(f.due)); } } })).catch((e) => toast({ message: e.message, kind: "error" })) };
    return { label: t("Remind me if no reply"), icon: "bell", children: followUpMenu((d) => remind(r, d), () => setPickRemind(r)) };
  };

  // What the reader's toolbar uses: act on single messages by id (also inside a conversation).
  const readerAct = useStableFn(async (action: BulkAction, ids: string[], target?: Folder, extra: Record<string, unknown> = {}) => {
    try { await perform({ action, messageIds: ids, targetFolderId: target?.id, ...extra }, action, target); onFolderUpdate(); }
    catch (e: any) { toast({ message: e.message, kind: "error" }); throw e; }
  });
  const closeReader = useCallback(() => setSelection(null), []);
  // the reader's Mute: the open row's conversation
  const readerMute = useStableFn((muted: boolean) => { const row = selection && items.find((i) => keyOf(i) === selection.key); return muteRows([row ?? selection!.item], muted); });
  /** Keep the current search under a name, in the sidebar. */
  const saveSearch = async () => {
    if (!search) return;
    const query = search.q;
    const name = await dialog.prompt({ title: t("Save this search"), label: t("Name"), initial: query, confirmLabel: t("Save"), message: t("It shows in the sidebar, under Saved searches.") });
    if (!name) return;
    try {
      await api(`/accounts/${folder.accountId}/saved-searches`, { method: "POST", body: JSON.stringify({ name, query }) });
      await refreshLabels(folder.accountId);
      toast({ kind: "success", message: t("Saved search “{name}”", { name }) });
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
  };
  // the open conversation's last message here went: the next row opens instead
  const readerEmpty = useStableFn(() => {
    const nx = selection ? nextAfter(items, keyOf, selection.key, new Set([selection.key])) : null;
    if (nx && selection) setItems((cur) => cur.filter((i) => keyOf(i) !== selection.key));
    setSelection(nx ? selectionOf(nx) : null);
    setTimeout(() => refreshRef.current(), 300);
  });

  // ---- right-click menus ----
  const acctOf = (r: MessageItem) => r.accountId ?? folders.find((f) => f.id === r.folderId)?.accountId ?? folder.accountId;
  const compose = async (r: MessageItem, kind: "reply" | "replyAll" | "replyList" | "forward" | "draft") => {
    try {
      if (kind === "draft") {
        const d = await api<any>(`/messages/${r.id}/draft`);
        return onCompose({ accountId: d.accountId, identityId: d.identityId ?? undefined, to: d.to, cc: d.cc, bcc: d.bcc, subject: d.subject, body: d.text, html: d.html ?? undefined, inReplyTo: d.inReplyTo ?? undefined, references: d.references, attachments: d.attachments, draftUid: d.uid, security: d.security ?? undefined, readReceipt: !!d.readReceipt });
      }
      const m = await cload<MessageFull>(`/messages/${r.id}`);
      const place = folders.find((f) => f.id === String(m.folderId)) ?? folder;
      onCompose(kind === "forward" ? forwardInit(m, accounts, acctOf(r), place) : kind === "replyList" ? replyToListInit(m, accounts, acctOf(r), place) : replyInit(m, accounts, acctOf(r), kind === "replyAll", place));
    } catch (e: any) { toast({ message: e.message, kind: "error" }); }
  };
  /** The original messages attached whole (.eml), not quoted; one message also picks the address it reached. */
  const forwardAsAttachments = async (rows: MessageItem[]) => {
    const first = rows.length === 1 ? await cload<MessageFull>(`/messages/${rows[0]!.id}`).catch(() => undefined) : undefined;
    onCompose(forwardAsAttachmentInit(rows, accounts, acctOf(rows[0]!), first, first && (folders.find((f) => f.id === String(first.folderId)) ?? folder)));
  };
  /** Labels as on/off switches: checked when every one of `rows` has it, so choosing it adds or removes it for all. */
  const labelItems = (rows: MessageItem[]): MenuItem[] => allLabels.length
    ? allLabels.map((l) => { const all = rows.length > 0 && rows.every((r) => (r.labels ?? []).includes(l.slug)); return { label: l.name, checked: all, onClick: () => runBulk(all ? "unlabel" : "label", undefined, rows, { label: l.slug }) }; })
    : [{ label: noLabelsYet(accounts.find((a) => a.id === folder.accountId)), disabled: true, onClick: () => {} }];
  /**
   * The right-click menu of a message (or of a selection): the everyday actions as a row of icons on top, then what needs a
   * choice (snooze, move, labels), then the sender's own submenu and More for what is rarely used.
   */
  const rowMenu = (rows: MessageItem[]): MenuItem[] => {
    const one = rows.length === 1 ? rows[0]! : null;
    const inDrafts = folder.specialUse === "\\Drafts";
    const items: MenuItem[] = [];
    // the icon row: reply, reply all, forward | archive, delete | read, star (the reader's and the toolbar's order)
    const icons: MenuItem[] = [];
    if (one && !inDrafts) {
      icons.push({ label: t("Reply"), icon: "reply", hint: hint("reply"), onClick: () => compose(one, "reply") },
        { label: t("Reply all"), icon: "replyAll", hint: hint("replyAll"), onClick: () => compose(one, "replyAll") },
        { label: t("Forward"), icon: "forward", hint: hint("forward"), onClick: () => compose(one, "forward") });
    }
    if (mayRemove && (isUnified || (archive && folder.id !== archive.id))) icons.push({ label: t("Archive"), icon: "archive", hint: hint("archive"), onClick: () => runBulk("move", undefined, rows, { __archive: true }) });
    if (mayRemove) icons.push({ label: inTrash ? t("Delete forever…") : t("Delete"), icon: "trash", hint: hint("delete"), danger: true, onClick: () => { if (inTrash) confirmDelete(rows); else runBulk("delete", undefined, rows); } });
    const unread = rows.some((r) => !r.seen);
    if (maySeen) icons.push({ label: unread ? t("Mark as read") : t("Mark as unread"), icon: unread ? "mailOpen" : "mail", hint: hint(unread ? "read" : "unread"), onClick: () => runBulk(unread ? "read" : "unread", undefined, rows) });
    const starred = rows.every((r) => r.flagged);
    if (mayFlag) icons.push({ label: starred ? t("Remove star") : t("Star"), icon: "star", hint: hint("star"), onClick: () => runBulk(starred ? "unstar" : "star", undefined, rows) });
    if (one && inDrafts) items.push({ label: t("Edit draft"), icon: "edit", onClick: () => compose(one, "draft") });
    if (icons.length) items.push({ label: t("Quick actions"), row: icons });
    if (items.length) items.push({ divider: true, label: "" });

    // what needs a choice, or is less common
    if (mayRemove) items.push({ label: t("Snooze"), icon: "clock", hint: hint("snooze"), children: timeMenu((d) => runBulk("snooze", undefined, rows, { until: d.toISOString() }), () => setPickRows(rows)) });
    if (!isUnified && mayRemove) items.push({ label: t("Move to"), icon: "move", hint: hint("move"), filterable: true, children: targets.filter((f) => search || f.id !== folder.id).map((f) => ({ label: folderPath(f), onClick: () => runBulk("move", f, rows) })) });
    if (!isUnified && mayFlag) items.push({ label: t("Labels"), icon: "tag", children: labelItems(rows) });
    if (mayRemove && mayMute) items.push(muteItem(rows));
    if (hasJunk && mayRemove) items.push({ label: inJunk ? t("Not spam") : t("Report spam"), icon: "spam", hint: hint("spam"), onClick: () => runBulk(inJunk ? "notspam" : "spam", undefined, rows) });
    if (one && folder.specialUse === "\\Sent") items.push(remindItem(one));
    if (items.length && !items[items.length - 1]!.divider) items.push({ divider: true, label: "" });

    // about the person who wrote it
    if (one && one.fromAddr && !inDrafts && folder.specialUse !== "\\Sent") {
      items.push({ label: one.fromName || one.fromAddr, icon: "user", children: [
        { label: t("Find their messages"), icon: "search", onClick: () => window.dispatchEvent(new CustomEvent("brevduva:search", { detail: `from:${one.fromAddr}` })) },
        vipMenuItem(vips, { name: one.fromName, address: one.fromAddr }, (message, error) => toast({ message, kind: error ? "error" : "success" })),
        { divider: true, label: "" },
        { label: t("Make a filter from this message…"), icon: "filter", onClick: () => setFilterFrom(one.id) },
      ] });
    }

    // what is rarely used
    const more: MenuItem[] = [];
    if (one && !inDrafts) {
      // known once the message was opened or hovered (its details are cached then)
      if (peek<MessageFull>(`/messages/${one.id}`)?.listPost) more.push({ label: t("Reply to list"), icon: "thread", hint: hint("replyList"), onClick: () => compose(one, "replyList") });
      more.push({ label: t("Forward as attachment"), icon: "forward", onClick: () => forwardAsAttachments([one]) });
    } else if (!one && !inDrafts && rows.length <= 20) {
      more.push({ label: tn("Forward {count} message as an attachment", "Forward {count} messages as attachments", rows.length), icon: "forward", onClick: () => forwardAsAttachments(rows) });
    }
    if (!isUnified) more.push({ label: t("Copy to"), icon: "copy", filterable: true, children: targets.map((f) => ({ label: folderPath(f), onClick: () => runBulk("copy", f, rows) })) });
    if (one) {
      if (more.length) more.push({ divider: true, label: "" });
      if (inDrafts || folder.specialUse === "\\Sent" || !one.fromAddr) more.push({ label: t("Make a filter from this message…"), icon: "filter", onClick: () => setFilterFrom(one.id) });
      more.push({ label: t("View source and headers"), icon: "info", onClick: () => setSourceId(one.id) }, { label: t("Download as .eml"), icon: "download", onClick: () => { window.location.href = `/api/messages/${one.id}/source?download=1`; } });
    }
    if (more.length) items.push({ label: t("More"), icon: "more", children: more });
    while (items.length && items[items.length - 1]!.divider) items.pop();
    return items;
  };
  // what the list shows (all, unread, starred, with attachments): one small menu in the heading's row, with
  // View and Sort (not in the Screener, which lists senders); just its icon while it shows everything
  const filterMenu = category !== "screener" && (
    <div className={`list-filter${filter !== "all" ? " on" : ""}`}>
      <Menu icon="filter" label={t(FILTER_LABELS[filter])} iconOnly={filter === "all"} title={filter === "all" ? t("Filter") : `${t("Filter")}: ${t(FILTER_LABELS[filter])}`} align="right"
        items={(Object.keys(FILTER_LABELS) as FilterKey[]).map((k) => ({ label: t(FILTER_LABELS[k]), checked: filter === k, onClick: () => setFilter(k) }))} />
    </div>
  );
  const onRowContext = (e: React.MouseEvent, m: MessageItem, key: string) => {
    const rows = checked.has(key) && checked.size > 1 ? selectedItems : [m]; // right-click inside a selection acts on all of it
    setCtxKey(key);
    ctxMenu(e, rowMenu(rows), () => setCtxKey(null));
  };
  const onListContext = (e: React.MouseEvent) => {
    if ((e.target as Element).closest(".msg-row")) return;
    ctxMenu(e, [
      { label: t("Refresh"), icon: "refresh", onClick: refreshNow },
      { label: t("Select all loaded"), icon: "check", hint: hint("selectAll"), onClick: selectAllLoaded },
      ...(search ? [] : [{ label: t("Sort by"), icon: "sort" as const, children: sortItems }]),
    ]);
  };

  // dragging a selected row drags the whole selection onto a folder in the sidebar
  const dragPayload = (m: MessageItem, key: string) => {
    if (checked.has(key) && checked.size > 1 && !wholeFolder) {
      const accts = new Set(selectedItems.map(acctOf));
      return { type: BULK, data: JSON.stringify({
        messageIds: selectedItems.filter((i) => !(threadMode && i.threadId)).map((i) => i.id),
        threadIds: selectedItems.filter((i) => threadMode && i.threadId).map((i) => i.threadId), folderId: folder.id }),
        accountId: accts.size === 1 ? [...accts][0]! : null };
    }
    return { type: MESSAGE, data: m.id, accountId: acctOf(m) };
  };

  // ---- keyboard ----
  const openRow = (index: number) => {
    const m = items[index]; if (!m) return;
    setSelection(selectionOf(m));
    scrollToRow.current?.(index);
    anchor.current = index; rangeCursor.current = index; // a newly opened message is where a Shift+arrow selection starts
    // the next and previous rows are what j / k open next: warm them now
    for (const n of [items[index + 1], items[index - 1]]) {
      if (!n) continue;
      prefetch(`/messages/${n.id}`);
      if (threadMode && n.threadId && (n.count ?? 1) > 1) prefetch(`/threads/${n.threadId}?folderId=${folder.id}`);
    }
  };
  /** j / k / Enter from the list: the opened row takes the keyboard focus, so Tab goes on into the message (not back to the top). */
  const openRowByKey = (index: number) => {
    const from = document.activeElement;
    openRow(index);
    if (from && from !== document.body && !scroller.current?.contains(from)) return;
    requestAnimationFrame(() => requestAnimationFrame(() => scroller.current?.querySelector<HTMLElement>("button.msg.active")?.focus({ preventScroll: true })));
  };
  /** Shift+Down / Shift+Up: select the messages from where you started to the one you moved to (like Shift+click). */
  const extendSelection = (d: number) => {
    if (!items.length) return;
    const start = anchor.current ?? (curIndex >= 0 ? curIndex : 0);
    const to = Math.max(0, Math.min(items.length - 1, (rangeCursor.current ?? start) + d));
    anchor.current = start; rangeCursor.current = to;
    setWholeFolder(false);
    setChecked(new Set(items.slice(Math.min(start, to), Math.max(start, to) + 1).map(keyOf)));
    scrollToRow.current?.(to);
  };
  const curIndex = selection ? items.findIndex((i) => keyOf(i) === selection.key) : -1;
  // what the keys and the command palette can do here (shortcuts.ts names them, commands.ts runs them)
  // (the Screener's rows are senders, not this list: the list's keys have nothing to act on there)
  useActions("mail", () => mailActs({
    items: noList ? [] : items, curIndex: noList ? -1 : curIndex, selection: selection && { threadId: selection.threadId, messageId: selection.messageId }, anyChecked, selectedItems, search,
    may: { remove: mayRemove, flag: mayFlag, seen: maySeen, mute: mayMute, junk: hasJunk, archive: mayRemove && (isUnified || (!!archive && folder.id !== archive.id)), fileAway: !isUnified },
    inJunk, inTrash, threadPref, scroller: scroller.current,
    openWindow: ownWindows ? (id) => { if (!openMessageWindow(id)) toast({ kind: "error", message: t("A new window could not be opened.") }); } : undefined,
    do: {
      open: openRowByKey, toggle: (i) => toggleRow(i, false), extend: extendSelection, selectAll: selectAllLoaded, clear: clearSel, close: () => setSelection(null),
      bulk: (action, rows, extra) => runBulk(action, undefined, rows, extra), askDelete, confirmDelete, mute: muteToggle,
      menu: (items, filterable) => ctxMenu(menuAt(scroller.current), items, undefined, filterable ? { filterable: true } : undefined),
      folders: (fn) => folderItems(fn, false), moveTargets: (fn) => folderItems(fn, true), move: (f, rows) => runBulk("move", f, rows), copy: (f, rows) => runBulk("copy", f, rows),
      labels: labelItems, snoozeMenu: (rows) => timeMenu((d) => runBulk("snooze", undefined, rows, { until: d.toISOString() }), () => setPickRows(rows)),
      refresh: refreshNow, threads: () => setThreadPref(!threadPref), saveSearch, source: setSourceId, makeFilter: setFilterFrom,
    },
    // the split inbox's tabs: previous, next
    tabs: tabbed ? (step) => { const i = INBOX_TABS.findIndex((x) => x.id === tab); setTab(INBOX_TABS[(i + step + INBOX_TABS.length) % INBOX_TABS.length]!.id); } : undefined,
  }));

  // the Screener: open a sender's newest message, or decide about them (with Undo, also on "z")
  const openWaiting = (w: Waiting) => {
    const item: MessageItem = { id: w.messageId, uid: "", subject: w.subject, fromName: w.name, fromAddr: w.address, date: w.date, seen: w.unread === 0,
      flagged: false, answered: false, hasAttachments: false, folderId: w.folderId };
    setSelection({ key: `m${w.messageId}`, messageId: w.messageId, threadId: null, item });
  };
  const decideSender = async (w: Waiting, d: Decision) => {
    const who = w.name || w.address;
    setScreener((cur) => cur && { ...cur, senders: cur.senders.filter((x) => x.address !== w.address), counts: { ...cur.counts, screener: Math.max(0, cur.counts.screener - 1) } });
    setSelection((sel) => (sel && sel.item.fromAddr.toLowerCase() === w.address ? null : sel));
    try {
      const r = await decide(w.address, d);
      const undo = async () => {
        try { await undecide(w.address); for (const u of r.undo) await undoMove(u); }
        catch (e: any) { toast({ kind: "error", message: e.message }); }
        clearLastUndo(); reloadScreener(); onFolderUpdate(); setReloadTick((t) => t + 1);
      };
      toast({ message: decidedText(r, who), action: { label: t("Undo"), run: () => { undo(); } } });
      setLastUndo(() => { undo(); });
      if (r.moved) onFolderUpdate();
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
    reloadScreener();
  };

  const sortItems: MenuItem[] = (Object.keys(SORT_LABELS) as SortKey[]).filter((k) => !isUnified || k.startsWith("date")).map((k) => ({ label: t(SORT_LABELS[k]), checked: sort === k, onClick: () => setSort(k) }));
  const folderItems = (fn: (f: Folder) => void, skipCurrent: boolean): MenuItem[] =>
    targets.filter((f) => !skipCurrent || search || f.id !== folder.id).map((f) => ({ label: folderPath(f), icon: undefined, onClick: () => fn(f) }));

  // the rows' handlers: always the latest closures, behind one object that never changes
  const rowLive = useRef<RowFns>(null!);
  /** The last plain click that opened a row: a second click there soon after is a double-click (desktop app: a window of its own). */
  const rowClick = useRef<RowClick | null>(null);
  /**
   * The second click of a double-click on a row: the message in a window of its own. The reader the first click opened stays
   * beside the list; over the list (no reading pane, a narrow window) the second click lands on it instead, and it goes.
   */
  const doubleClicked = (e: React.MouseEvent, onReader = false) => {
    if (!ownWindows || !secondClick(rowClick.current, e)) return false;
    const id = rowClick.current!.id;
    rowClick.current = null;
    e.preventDefault(); e.stopPropagation();
    openMessageWindow(id);
    if (onReader) closeReader();
    return true;
  };
  rowLive.current = {
    open: (e, index) => {
      // Ctrl/⌘-click adds or removes this message from the selection, Shift-click selects the range from the last one
      if (e.metaKey || e.ctrlKey || e.shiftKey) {
        e.preventDefault();
        rowClick.current = null;
        if (e.detail >= 2) return; // (a quick second click is not a second toggle, nor a window)
        if (checked.size === 0 && selection) setChecked(new Set([selection.key])); // the message that is open counts as the first one
        toggleRow(index, e.shiftKey && !(e.metaKey || e.ctrlKey));
        return;
      }
      if (doubleClicked(e)) return;
      const m = items[index];
      rowClick.current = m && e.detail === 1 ? { id: m.id, t: e.timeStamp, x: e.clientX, y: e.clientY } : null;
      openRow(index);
    },
    toggle: toggleRow, context: onRowContext, hover: prefetchSoon, leave: () => clearTimeout(hoverTimer.current),
    drag: (e, m, key) => { const d = dragPayload(m, key); e.dataTransfer.setData(d.type, d.data); e.dataTransfer.effectAllowed = "move"; startMailDrag(d.type, d.data, d.accountId); },
    unsubscribe: (m) => { unsubscribeRow(m.id, dialog, toast); },
  };
  const rowFns = useMemo<RowFns>(() => ({
    open: (e, i) => rowLive.current.open(e, i), toggle: (i, s) => rowLive.current.toggle(i, s), context: (e, m, k) => rowLive.current.context(e, m, k),
    hover: (m) => rowLive.current.hover(m), leave: () => rowLive.current.leave(), drag: (e, m, k) => rowLive.current.drag(e, m, k),
    unsubscribe: (m) => rowLive.current.unsubscribe(m),
  }), []);

  const reading = !!selection;
  const viewItems: MenuItem[] = [
    ...LIST_LAYOUTS.map((l) => ({ label: t(l.label), checked: layout === l.id, onClick: () => { setLayout(l.id); if (l.id === "table" && pane === "right") setPane("below"); } })),
    { label: "", divider: true },
    ...(["right", "below", "off"] as const).map((p) => ({ label: p === "right" ? t("Reading pane on the right") : p === "below" ? t("Reading pane below") : t("No reading pane"), checked: pane === p, onClick: () => setPane(p) })),
    { label: "", divider: true },
    { label: t("Sender pictures"), checked: pictures, disabled: layout === "compact" || layout === "table", onClick: () => setPictures(!picturesPref) },
    { label: t("Group by date"), checked: groupPref, onClick: () => setGroupPref(!groupPref) },
    { label: "", divider: true },
    ...(layout === "table" ? [
      { label: t("Columns…"), icon: "rows" as const, onClick: () => {
        // the Menu put the focus back on its button before this: open beside it
        const r = (document.activeElement instanceof HTMLElement ? document.activeElement : document.querySelector(".list-pane"))?.getBoundingClientRect();
        setColsMenu({ x: r ? r.right - 260 : 100, y: r ? r.bottom + 6 : 100 });
      } },
    ] : [
      { label: t("Show in list"), heading: true },
      ...SHOW_FIELDS.map((f) => ({ label: t(f.label), checked: show[f.id], onClick: () => setShow(f.id, !show[f.id]) })),
      ...(layout === "preview" ? ([1, 2] as const).map((n) => ({ label: tn("Preview text: {count} line", "Preview text: {count} lines", n), checked: previewLines === n, onClick: () => setPref("listPreviewLines", n) })) : []),
    ]),
    { label: "", divider: true },
    { label: t("More in Settings…"), onClick: () => window.dispatchEvent(new CustomEvent("brevduva:open-settings", { detail: { kind: "look" } })) },
  ];
  /** A table column's heading: sorts by it (Date flips between newest and oldest first). */
  const sortHead = (label: string, by: SortKey | "date", className = "") => {
    const on = by === "date" ? dated : sort === by;
    const up = by === "date" ? sort === "date_asc" : by !== "size"; // names A to Z, sizes largest first
    const usable = !search && (!isUnified || by === "date");
    return (
      <button className={`th${on ? " on" : ""} ${className}`} disabled={!usable} aria-pressed={on} title={usable ? t("Sort by {column}", { column: label.toLowerCase() }) : undefined}
        onClick={() => setSort(by === "date" ? (sort === "date_desc" ? "date_asc" : "date_desc") : by)}>
        {label}{on && <Icon name={up ? "arrowUp" : "arrowDown"} size={11} />}
      </button>
    );
  };
  const emptyMsg = search ? t("No matching messages") : category === "important" ? t("Nothing important here") : category === "newsletters" ? t("No newsletters") : category === "notifications" ? t("No notifications") : filter === "unread" ? t("No unread messages") : filter === "starred" ? t("No starred messages") : filter === "attachments" ? t("No messages with attachments") : folder.specialUse === "\\Inbox" ? t("Your inbox is empty") : t("No messages here");

  return (
    <div className={`mail pane-${pane}${reading ? " reading" : ""}`}>
      {/* phones: the folder sidebar with "New message" is a drawer, so writing gets its own round button */}
      <button className="fab" title={t("New message")} aria-label={t("New message")} onClick={() => onCompose({ accountId: accounts.some((a) => a.id === folder.accountId) ? folder.accountId : undefined })}><Icon name="compose" size={20} /></button>
      <section className={`list-pane layout-${layout}${pictures ? "" : " no-pics"}`} aria-label={t("Messages")} style={layout === "table" ? { "--tcols": tableTemplate(cols) } as React.CSSProperties : undefined}>
        {anyChecked ? (
          <div className="list-head bulk-head" role="toolbar" aria-label={t("Bulk actions")}>
            <label className="sel-all" title={t("Select / clear all loaded")}>
              <TriCheck state={allLoaded || wholeFolder ? "all" : "some"} onChange={() => (allLoaded || wholeFolder ? clearSel() : selectAllLoaded())} />
            </label>
            <b>{t("{count} selected", { count: fmtNumber(selectedCount) })}</b>
            {/* the same order as the reader's toolbar and the right-click menu: remove | mark | file */}
            {mayRemove && (isUnified || (archive && folder.id !== archive.id)) && <IconButton icon="archive" label={t("Archive")} hint={hint("archive")} disabled={bulkBusy} onClick={() => runBulk("move", undefined, selectedItems, { __archive: true })} />}
            {mayRemove && <IconButton icon="trash" label={inTrash ? t("Delete forever…") : t("Delete")} hint={hint("delete")} danger disabled={bulkBusy} onClick={askDelete} />}
            {hasJunk && mayRemove && <IconButton icon="spam" label={inJunk ? t("Not spam") : t("Report spam")} hint={hint("spam")} disabled={bulkBusy} onClick={() => runBulk(inJunk ? "notspam" : "spam")} />}
            {(maySeen || mayFlag || mayRemove) && <span className="sep" />}
            {maySeen && <IconButton icon="mailOpen" label={t("Mark as read")} hint={hint("read")} disabled={bulkBusy} onClick={() => runBulk("read")} />}
            {maySeen && <IconButton icon="mail" label={t("Mark as unread")} hint={hint("unread")} disabled={bulkBusy} onClick={() => runBulk("unread")} />}
            {mayFlag && <IconButton icon="star" label={selectedItems.length && selectedItems.every((r) => r.flagged) ? t("Remove star") : t("Star")} hint={hint("star")} disabled={bulkBusy}
              onClick={() => runBulk(selectedItems.length && selectedItems.every((r) => r.flagged) ? "unstar" : "star")} />}
            {mayRemove && <Menu icon="clock" iconOnly label={t("Snooze")} title={withHint(t("Snooze"), hint("snooze"))} items={timeMenu((d) => runBulk("snooze", undefined, selectedItems, { until: d.toISOString() }), () => setPickRows(selectedItems))} />}
            {mayRemove && mayMute && (() => { const all = selectedItems.length > 0 && selectedItems.every((r) => r.muted); return <IconButton icon={all ? "bell" : "bellOff"} label={all ? t("Unmute") : t("Mute")} hint={hint("mute")} disabled={bulkBusy} onClick={() => muteRows(selectedItems, !all)} />; })()}
            {!isUnified && <span className="sep" />}
            {!isUnified && mayRemove && <Menu icon="move" label={t("Move to")} title={withHint(t("Move to"), hint("move"))} filterable items={folderItems((f) => runBulk("move", f), true)} />}
            {!isUnified && <Menu icon="copy" iconOnly label={t("Copy to")} filterable items={folderItems((f) => runBulk("copy", f), false)} />}
            {!isUnified && mayFlag && <Menu icon="tag" iconOnly label={t("Labels")} items={labelItems(selectedItems)} />}
            <span style={{ flex: 1 }} />
            <IconButton icon="x" label={t("Clear selection")} hint={hint("close")} onClick={clearSel} />
          </div>
        ) : search ? (
          <>
            <div className="list-head">
              <label className="sel-all" title={t("Select all loaded")}><TriCheck state="none" onChange={selectAllLoaded} /></label>
              <h2>{t("Results")}</h2>
              <span className="hint">
                {searchBusy ? (search.text ? t("Searching the mail server…") : t("Searching…")) : meta ? t("{count} found", { count: `${fmtNumber(meta.total)}${meta.capped ? "+" : ""}` }) : ""}
                {!searchBusy && meta?.pulling && <span className="search-pulling"> · {t("Looking for older mail on the server…")}</span>}
                {!searchBusy && meta?.index?.enabled && meta.index.indexed < meta.index.total && (
                  <span className="folder-chip search-index" title={t("Message text is still being indexed, so text matches may be incomplete")}>
                    {t("Text index {percent}%", { percent: Math.floor((meta.index.indexed / Math.max(1, meta.index.total)) * 100) })}
                  </span>
                )}
              </span>
              <span className="spacer" />
              <IconButton icon="plus" label={t("Save this search…")} onClick={saveSearch} />
              <IconButton icon="x" label={t("Clear search")} hint={hint("close")} onClick={search.onClear} />
            </div>
            <div className="list-tools">
              <select aria-label={t("Search scope")} value={search.scope} onChange={(e) => search.onScope(e.target.value as "all" | "folder")}>
                <option value="all">{t("All folders")}</option>
                <option value="folder">{t("Only {folder}", { folder: folderLabel(folder) })}</option>
              </select>
              <label className="check-row hint search-text-opt" title={indexOn ? t("Message text is already searched from the local index. This also asks the mail server (slower).") : t("Ask the mail server to search inside message bodies. Slower. Turn on the text index in {page} for instant text search.", { page: syncPage(accounts.find((a) => a.id === folder.accountId)) })}>
                <input type="checkbox" checked={search.text} onChange={(e) => search.onText(e.target.checked)} /> {indexOn ? t("Also ask the server") : t("Search message text")}
              </label>
            </div>
          </>
        ) : (
          <>
            <div className="list-head">
              <label className="sel-all" title={t("Select all loaded")}><TriCheck state="none" onChange={selectAllLoaded} /></label>
              <h2>{folderLabel(folder)}</h2>
              <span className="hint">{fmtNumber(folder.total)}{reach !== "ok" ? <span title={[reach === "offline" ? (asOf ? t("This computer is offline; last synced {when}.", { when: asOf }) : t("This computer is offline.")) : (asOf ? t("The mail server cannot be reached; last synced {when}.", { when: asOf }) : t("The mail server cannot be reached.")), t("Everything synced so far stays here and can be read; what you change is made on the server when the connection is back.")].join(" ")}> · {t("offline")}</span> : folder.queued ? ` · ${t("waiting for other imports…")}` : syncing ? ` · ${t("syncing…")}` : ""}
                {pending > 0 && <span title={tn("{count} change made while the mail server could not be reached; made on the server as soon as it can be reached.", "{count} changes made while the mail server could not be reached; made on the server as soon as it can be reached.", pending)}> · {t("{count} waiting", { count: fmtNumber(pending) })}</span>}</span>
              <span className="spacer" />
              {tools && createPortal(<IconButton icon="refresh" label={t("Refresh")} className={refreshing ? "spin" : ""} disabled={refreshing} onClick={refreshNow} />, tools)}
              {filterMenu}
              <Menu icon="rows" label={t("View")} iconOnly items={viewItems} align="right" title={t("View: layout and reading pane")} />
              {layout !== "table" && <Menu icon="sort" label={t("Sort")} iconOnly items={sortItems} align="right" title={t("Sort: {order}", { order: t(SORT_LABELS[sort]) })} />}
              <IconButton icon="thread" label={isUnified ? t("Conversations are not shown in All inboxes") : !dated ? t("Conversations need sorting by date") : threadPref ? t("Conversations are on") : t("Group into conversations")} active={threadPref && dated} disabled={!dated || isUnified} onClick={() => setThreadPref(!threadPref)} />
            </div>
            {tabbed && (
              <div className="inbox-bar">
              <div className="inbox-tabs" role="tablist" aria-label={t("Inbox")}>
                {INBOX_TABS.map((it) => {
                  const n = screener?.counts[it.id] ?? 0;
                  return (
                    <button key={it.id} role="tab" aria-selected={tab === it.id} className={tab === it.id ? "on" : ""} title={t("{hint} ([ and ] switch tabs)", { hint: t(it.hint) })} onClick={() => setTab(it.id)}>
                      {t(it.label)}{n > 0 && <span className="tab-count" title={it.id === "screener" ? t("{count} waiting", { count: fmtNumber(n) }) : t("{count} unread", { count: fmtNumber(n) })}>{fmtNumber(n)}</span>}
                    </button>
                  );
                })}
              </div>
              </div>
            )}
            {isInbox && splitKnown && !split && !hintDone && (
              <div className="note split-hint" role="note">
                <span>{tNode("{title} Mail from people you know on its own tab, newsletters and notifications on theirs, and a Screener for people writing to you for the first time.", { title: <b>{t("Try the split inbox.")}</b> })}</span>
                <span className="row">
                  <button className="btn sm primary" onClick={() => { setSplit(true).then(() => setHintDone(true)).catch((e) => toast({ kind: "error", message: e.message })); }}>{t("Turn on")}</button>
                  <button className="btn sm ghost" onClick={() => setHintDone(true)}>{t("Not now")}</button>
                </span>
              </div>
            )}
          </>
        )}
        {canWhole && allLoaded && !wholeFolder && next && wholeCount > items.length && (
          <div className="note" style={{ margin: "0 12px 8px" }}>
            {threadMode ? tn("The {count} loaded conversation is selected.", "The {count} loaded conversations are selected.", items.length) : tn("The {count} loaded message is selected.", "The {count} loaded messages are selected.", items.length)}{" "}
            <button className="btn link" onClick={() => setWholeFolder(true)}>{filter === "unread" ? tn("Select the {count} unread message in {folder}", "Select all {count} unread messages in {folder}", wholeCount, { folder: folderLabel(folder) }) : tn("Select the {count} message in {folder}", "Select all {count} messages in {folder}", wholeCount, { folder: folderLabel(folder) })}</button>
          </div>
        )}
        {wholeFolder && (
          <div className="note" style={{ margin: "0 12px 8px" }}>
            {filter === "unread" ? tn("The {count} unread message in {folder} is selected.", "All {count} unread messages in {folder} are selected.", wholeCount, { folder: folderLabel(folder) }) : tn("The {count} message in {folder} is selected.", "All {count} messages in {folder} are selected.", wholeCount, { folder: folderLabel(folder) })}{" "}
            <button className="btn link" onClick={clearSel}>{t("Clear selection")}</button>
          </div>
        )}
        {meta?.notes.map((n) => <div key={n} className="note warning" style={{ margin: "0 12px 8px" }}>{serverText(n)}</div>)}
        {folder.syncError && !rechecking && (
          // shown only once a fresh attempt failed too (App checks again when you come back to the tab)
          <div className="note warning sync-warning" role="status" style={{ margin: "0 12px 8px" }}>
            <span>{t("This folder could not be updated. {error}", { error: serverText(folder.syncError) })}</span>
            <button className="btn sm" onClick={() => window.dispatchEvent(new Event("brevduva:recheck"))}>{t("Try again")}</button>
          </div>
        )}
        {layout === "table" && (
          <TableHead cols={cols} onCols={setCols} onMenu={(x, y) => setColsMenu({ x, y })}
            head={(id) => { const c = COLS[id]; if (id === "from" && sent) return <span className="th">{t("To")}</span>; return c.sort ? sortHead(t(c.label), c.sort) : id === "attach" ? <span className="th" title={t(c.label)} aria-label={t(c.label)}><Icon name="paperclip" size={12} /></span> : <span className="th">{t(c.label)}</span>; }} />
        )}
        {layout === "table" && colsMenu && <ColumnsMenu x={colsMenu.x} y={colsMenu.y} cols={cols} onCols={setCols} onClose={() => setColsMenu(null)} />}
        {category === "screener" ? (
          <div className="list-scroll">
            <ScreenerList senders={screener?.senders ?? null} activeId={selection?.messageId} onOpen={openWaiting} onDecide={decideSender} />
          </div>
        ) : (
        <div className={`list-scroll${search && searchBusy && items.length ? " stale" : ""}`} aria-busy={search ? searchBusy : undefined} ref={scroller} onContextMenu={onListContext}>
          {items.length === 0 && (!ready || (!!search && searchBusy)) && <div role="status" aria-label={search ? t("Searching") : t("Loading messages")}>{Array.from({ length: 8 }, (_, i) => <div key={i} className="skeleton-row" />)}</div>}
          {items.length === 0 && ready && !(search && searchBusy) && (
            <div className="list-empty">
              <EmptyState icon={search ? "search" : folderIconFor(folder)} title={syncing && !search ? t("Syncing…") : emptyMsg}
                action={!search && filter !== "all" ? <button className="btn" onClick={() => setFilter("all")}>{t("Show all messages")}</button> : undefined} />
            </div>
          )}
          <MessageList items={items} keyOf={keyOf} rowHeight={ROW} scroller={scroller} scrollTo={scrollToRow} loadMore={loadMore} hasNext={!!next} checked={checked} wholeFolder={wholeFolder}
            ctxKey={ctxKey} activeKey={selection?.key} threadMode={threadMode} showFolder={!!search} showAccount={isUnified && accounts.length > 1} allLabels={allLabels} look={look} grouped={grouped} fns={rowFns} />
          {!next && !search && !isUnified && (folder.olderOnServer ?? 0) > 0 && filter === "all" && (
            <div className="older-footer">
              <Icon name="clock" size={18} />
              <div style={{ flex: 1, minWidth: 0 }}>
                {(() => { const messages = <b>{tn("{count} older message", "{count} older messages", folder.olderOnServer!)}</b>; return folder.olderOnServer === 1 ? tNode("{messages} is on the server and not loaded yet.", { messages }) : tNode("{messages} are on the server and not loaded yet.", { messages }); })()}
                <div className="hint">{t("Search already looks through them. Load them to browse the list.")}</div>
              </div>
              <button className="btn sm" disabled={loadingOlder || folder.queued} onClick={() => loadOlderMail(5000)}>{loadingOlder ? t("Loading…") : t("Load {count} more", { count: fmtNumber(5000) })}</button>
              {folder.olderOnServer! > 5000 && <button className="btn sm ghost" disabled={loadingOlder} onClick={() => loadOlderMail("all")}>{t("Load all")}</button>}
            </div>
          )}
        </div>
        )}
      </section>
      {sourceId && <SourceModal messageId={sourceId} onClose={() => setSourceId(null)} />}
      {filterFrom && <MakeFilter messageId={filterFrom} onClose={() => setFilterFrom(null)} />}
      {pickRemind && <PickTime title={t("Remind me if no reply by")} onPick={(d) => { remind(pickRemind, d); setPickRemind(null); }} onClose={() => setPickRemind(null)} />}
      {pickRows && <PickTime title={t("Snooze until")} onPick={(d) => { runBulk("snooze", undefined, pickRows, { until: d.toISOString() }); setPickRows(null); }} onClose={() => setPickRows(null)} />}
      {pane === "below"
        ? <Resizer key="y" axis="y" cssVar="--list-h" storageKey="ncmail.h.list" min={120} max={1200} label={t("Resize message list")} />
        : <Resizer key="x" cssVar="--list-w" storageKey="ncmail.w.list" min={280} max={720} label={t("Resize message list")} />}
      {/* (no reading pane: a row's double-click ends on the reader its first click put over the list) */}
      <section className="reader-pane" aria-label={t("Message")}
        onMouseDownCapture={(e) => { if (ownWindows && secondClick(rowClick.current, e)) { e.preventDefault(); e.stopPropagation(); } }}
        onClickCapture={(e) => { doubleClicked(e, true); }}>
        {selection
          ? <Reader key={selection.threadId ?? selection.messageId} selection={selection} folder={folders.find((f) => f.id === selection.item.folderId) ?? folder} folders={folders} accounts={accounts}
              onChanged={patchLocal} onUnseen={unseenLocal} onRemoved={removeLocal} onCompose={onCompose} act={readerAct} onBack={closeReader} onEmpty={readerEmpty}
              muted={!!selection.item.muted} onMute={readerMute} mayMute={mayMute} />
          : <div className="reader-empty"><EmptyState icon="mailOpen" title={t("Select a message to read")} text={hint("help") ? tNode("Tip: press {key} for keyboard shortcuts", { key: <kbd>{hint("help")}</kbd> }) : undefined} /></div>}
      </section>
    </div>
  );
}

const syncPage = (a?: AccountSummary) => settingsPath(a?.name, t("Sync and search"));

export const folderLabel = (f: { id?: string; name: string; specialUse: string | null }) => (f.specialUse === "\\Inbox" && f.id !== "unified" ? t("Inbox") : f.id === "unified" ? f.name : folderName(f));
const folderIconFor = (f: Folder): IconName => folderIcon(f.specialUse);
