import type { BulkAction, Folder, MessageItem, SearchState } from "./api.ts";
import { t } from "./i18n.ts";
import type { Acts } from "./commands.ts";
import type { MenuItem } from "./ui.tsx";
import { onControl } from "./listInput.ts";

/**
 * What the message list's commands do (shortcuts.ts names them): from a key and from the command palette alike. They act on
 * the checked messages, as the bulk bar and the right-click menu do; otherwise on the open one. MailView hands over its state
 * and its own functions, so nothing here is done another way than its buttons do it.
 */
export interface MailState {
  items: MessageItem[];
  /** the open row in `items` (-1: none) */
  curIndex: number;
  selection: { threadId: string | null; messageId: string } | null;
  anyChecked: boolean;
  selectedItems: MessageItem[];
  search?: SearchState;
  may: { remove: boolean; flag: boolean; seen: boolean; mute: boolean; junk: boolean; archive: boolean; fileAway: boolean };
  inJunk: boolean; inTrash: boolean; threadPref: boolean;
  scroller: HTMLElement | null;
  /** Opens a message in a window of its own (the desktop app); none where it cannot. */
  openWindow?: (id: string) => void;
  /** With the split inbox's tabs showing: moves `step` tabs on (-1 back). */
  tabs?: (step: number) => void;
  do: {
    open: (index: number) => void; toggle: (index: number) => void; extend: (d: number) => void; selectAll: () => void; clear: () => void; close: () => void;
    bulk: (action: BulkAction, rows: MessageItem[], extra?: Record<string, unknown>) => void;
    askDelete: () => void; confirmDelete: (rows?: MessageItem[], forever?: boolean) => void; mute: (rows: MessageItem[]) => void;
    menu: (items: MenuItem[], filterable?: boolean) => void;
    folders: (fn: (f: Folder) => void) => MenuItem[]; moveTargets: (fn: (f: Folder) => void) => MenuItem[];
    move: (f: Folder, rows: MessageItem[]) => void; copy: (f: Folder, rows: MessageItem[]) => void;
    labels: (rows: MessageItem[]) => MenuItem[]; snoozeMenu: (rows: MessageItem[]) => MenuItem[];
    refresh: () => void; threads: () => void; saveSearch: () => void; source: (id: string) => void; makeFilter: (id: string) => void;
  };
}

/** Where a menu opened from the keyboard or the palette appears: under the open (or first checked) row, else at the top of the list. */
export const menuAt = (scroller: HTMLElement | null) => {
  const el = scroller?.querySelector<HTMLElement>(".msg-row.checked, button.msg.active") ?? scroller;
  const r = el?.getBoundingClientRect();
  return { clientX: (r?.left ?? 0) + 24, clientY: (r?.top ?? 0) + Math.min(r?.height ?? 0, 40), preventDefault() {} };
};

const inReader = (e: KeyboardEvent, sel = ".reader") => !!(e.target as HTMLElement | null)?.closest?.(sel);
/** The arrow keys scroll an open message; j and k move from there too. */
const notArrowInReader = (e: KeyboardEvent) => !(e.key.startsWith("Arrow") && inReader(e));

export function mailActs(s: MailState): Acts {
  const { items, curIndex, selection, anyChecked, may, do: d } = s;
  const row = selection ? items[curIndex] : undefined;
  // checked messages come first, as in the bulk bar and the right-click menu; otherwise the open one
  const sel = anyChecked ? s.selectedItems : row ? [row] : [];
  const one = !anyChecked && row ? row : null;
  const any = sel.length > 0;
  /** the open message (not a conversation) is changed by the reader itself, so its buttons follow; it stays open, as with the buttons */
  const byReader = !!one && !selection!.threadId;
  const cmd = (name: string) => window.dispatchEvent(new CustomEvent("brevduva:cmd", { detail: name }));
  const starred = any && sel.every((r) => r.flagged);
  const muted = any && sel.every((r) => r.muted);
  const allRead = any && sel.every((r) => r.seen);
  return {
    next: { ok: items.length > 0, run: () => d.open(Math.min(items.length - 1, curIndex + 1)), keyOk: notArrowInReader },
    prev: { ok: items.length > 0, run: () => d.open(Math.max(0, curIndex - 1)), keyOk: notArrowInReader },
    open: { ok: !selection && items.length > 0, run: () => d.open(0), keyOk: (e) => !onControl(e) },
    openWindow: { ok: !!one && !!s.openWindow, run: () => one && s.openWindow?.(one.id) },
    close: { ok: anyChecked || !!selection || !!s.search, run: () => { if (anyChecked) d.clear(); else if (selection) d.close(); else s.search?.onClear(); } },
    select: { ok: !!row, run: () => d.toggle(curIndex) },
    extendDown: { ok: items.length > 0, run: () => d.extend(1), keyOk: (e) => !inReader(e) },
    extendUp: { ok: items.length > 0, run: () => d.extend(-1), keyOk: (e) => !inReader(e) },
    selectAll: {
      ok: items.length > 0, run: d.selectAll,
      keyOk: (e) => !inReader(e, ".reader-frame") && (document.activeElement === document.body || !!s.scroller?.contains(document.activeElement)),
    },
    reply: { ok: !!selection, run: () => cmd("reply") },
    replyAll: { ok: !!selection, run: () => cmd("replyAll") },
    replyList: { ok: !!selection, run: () => cmd("replyList") },
    forward: { ok: !!selection, run: () => cmd("forward") },
    archive: { ok: any && may.archive, run: () => d.bulk("move", sel, { __archive: true }) },
    delete: {
      ok: any && may.remove, label: s.inTrash ? t("Delete forever…") : undefined,
      run: () => { if (anyChecked) d.askDelete(); else if (s.inTrash) d.confirmDelete(sel); else d.bulk("delete", sel); },
    },
    // past Trash, always asked first; in Trash it is what Delete does already (one line for both in the palette)
    deleteForever: { ok: any && may.remove, hide: s.inTrash, run: () => d.confirmDelete(anyChecked ? undefined : sel, true) },
    spam: { ok: any && may.junk && may.remove, label: s.inJunk ? t("Not spam") : undefined, run: () => d.bulk(s.inJunk ? "notspam" : "spam", sel) },
    star: { ok: any && may.flag, label: starred ? t("Remove star") : t("Star"), run: () => { if (byReader) cmd("star"); else d.bulk(starred ? "unstar" : "star", sel); } },
    unread: { ok: any && may.seen, run: () => { if (byReader) cmd("unread"); else d.bulk("unread", sel); } },
    read: { ok: any && may.seen, run: () => { if (byReader) cmd("read"); else d.bulk("read", sel); } },
    // ⇧⌘U, as Apple Mail's: unread when all of them are read, otherwise read
    toggleRead: { ok: any && may.seen, run: () => { const to = allRead ? "unread" : "read"; if (byReader) cmd(to); else d.bulk(to, sel); } },
    move: { ok: any && may.remove && may.fileAway, run: () => d.menu(d.moveTargets((f) => d.move(f, sel)), true) },
    copy: { ok: any && may.fileAway, run: () => d.menu(d.folders((f) => d.copy(f, sel)), true) },
    label: { ok: any && may.flag && may.fileAway, run: () => d.menu(d.labels(sel)) },
    mute: { ok: any && may.remove && may.mute, label: muted ? (sel.length > 1 ? t("Unmute the conversations") : t("Unmute the conversation")) : (sel.length > 1 ? t("Mute the conversations") : t("Mute the conversation")), run: () => d.mute(sel) },
    snooze: { ok: any && may.remove, run: () => d.menu(d.snoozeMenu(sel)) },
    refresh: { ok: !s.search, run: d.refresh },
    threads: { ok: !s.search, label: s.threadPref ? t("Turn conversations off") : t("Group into conversations"), run: d.threads },
    saveSearch: { ok: !!s.search, run: d.saveSearch },
    source: { ok: !!one, run: () => one && d.source(one.id) },
    makeFilter: { ok: !!one, run: () => one && d.makeFilter(one.id) },
    prevTab: { ok: !!s.tabs, run: () => s.tabs?.(-1) },
    nextTab: { ok: !!s.tabs, run: () => s.tabs?.(1) },
  };
}

