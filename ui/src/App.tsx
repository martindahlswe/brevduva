import { usePendingChanges } from "./connection.ts";
import { latestOnly } from "./debounce.ts";
import { lazy, memo, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api, folderPath, liveEvents, refreshSoon, sortFolders, undoMove, type Folder } from "./api.ts";
import { load as cload, peek, lastView, rememberView } from "./cache.ts";
import type { SettingsPage } from "./Settings.tsx";
import { MailView } from "./MailView.tsx";
import type { ComposeInit, SentInfo } from "./Compose.tsx";
import { canPopOut, openSettingsWindow, openWindow, ownWindows, sentToast, useComposeWindows, useSettingsWindow } from "./popout.ts";
import { FolderTree } from "./FolderTree.tsx";
import { reloadVips, useVips, vipFolder, VIP_FOLDER } from "./vips.tsx";
import { SearchBox, type SearchHandle } from "./SearchBox.tsx";
import { Icon, folderIcon, type IconName } from "./icons.tsx";
import { PhoneShellProvider, usePhone, type PhoneShell } from "./phone.tsx";
import type { PaletteFolder } from "./Palette.tsx";
import { EmptyState, IconButton, isTyping, Skeleton, useDialog, useToast } from "./ui.tsx";
import { confirmDiscard } from "./settingsKit.tsx";
import { runLastUndo } from "./undoStack.ts";
import { getPref, setPref, usePref } from "./prefs.ts";
import { installKeys, useActions, useHints } from "./commands.ts";
import { CrashNotice } from "./CrashReport.tsx";
import { Resizer } from "./Resizer.tsx";
import { desktop, onDesktop, tellDesktopReady } from "./embed.ts";
import { ncBaseUrls } from "./nc.ts";
import { inOutbox, retryLabel, type ScheduledItem } from "./outbox.ts";
import { Help, Palette, Scheduled, WaitingReply } from "./modals.tsx";
import { refreshFollowUps, useFollowUps } from "./followUps.ts";
import { useContextMenu } from "./ContextMenu.tsx";
import { refreshLabels, useLabels, type Saved } from "./labels.ts";
import { useMenuBar, useMenuBarActions } from "./menuBar.ts";
import { joinable } from "./menuBarState.ts";
import { openTalk } from "./talk.ts";
import { N_, fmtNumber, serverText, t, useLang } from "./i18n.ts";
import { openMeeting } from "./meetingLink.ts";
import { sentCopyNote, type SentCopyEvent } from "./sentCopy.ts";
import type { CalEvent } from "./Calendar.tsx";
import { SmartFolders, acrossAccounts, useSmartCounts, useSmartFolder } from "./SmartFolders.tsx";

// The rich-text editor (ProseMirror) is most of the bundle but is not needed to show the inbox, so these load on demand: when
// someone shows they are about to use them (a pointer on or focus in "New message", Reply, Forward or "Account & settings", or the
// c/r/a/f/l keys), not for everyone a few seconds after start.
/** The four views, as the header's switch and the phone's tabs list them. */
const MODES: { id: Mode; icon: IconName; label: string }[] = [
  { id: "mail", icon: "mail", label: N_("Mail") }, { id: "calendar", icon: "calendar", label: N_("Calendar") },
  { id: "contacts", icon: "users", label: N_("Contacts") }, { id: "tasks", icon: "check", label: N_("Tasks") },
];
const loadCompose = () => import("./Compose.tsx");
const loadSettings = () => import("./Settings.tsx");
const Compose = lazy(() => loadCompose().then((m) => ({ default: m.Compose })));
const Settings = lazy(() => loadSettings().then((m) => ({ default: m.Settings })));
const CalendarApp = lazy(() => import("./Calendar.tsx").then((m) => ({ default: m.CalendarApp })));
const ContactsApp = lazy(() => import("./Contacts.tsx").then((m) => ({ default: m.ContactsApp })));
const TasksApp = lazy(() => import("./Tasks.tsx").then((m) => ({ default: m.TasksApp })));
const COMPOSE_INTENT = "[data-compose], .reader-toolbar [aria-label^='Reply'], .reader-toolbar [aria-label='Forward'], .reader-toolbar [aria-label^='Svara'], .reader-toolbar [aria-label='Vidarebefordra']";
function usePreload() {
  useEffect(() => {
    let compose = false, settings = false;
    const intent = (e: Event) => {
      const el = e.target instanceof Element ? e.target : null;
      if (!compose && (el?.closest(COMPOSE_INTENT) || (e instanceof KeyboardEvent && /^[crafl]$/.test(e.key) && !e.metaKey && !e.ctrlKey && !e.altKey && !typing(e.target)))) { compose = true; loadCompose().catch(() => {}); }
      if (!settings && el?.closest("[data-settings]")) { settings = true; loadSettings().catch(() => {}); }
      if (compose && settings) off();
    };
    const evs = ["pointerover", "focusin", "keydown"] as const;
    const off = () => evs.forEach((t) => document.removeEventListener(t, intent, true));
    evs.forEach((t) => document.addEventListener(t, intent, true));
    return off;
  }, []);
}

/** Keep the old array (and so skip re-rendering a long folder tree) when nothing visible changed. */
const sameFolders = (a: Folder[], b: Folder[]) =>
  a.length === b.length && a.every((x, i) => { const y = b[i]!; return x.id === y.id && x.path === y.path && x.name === y.name && x.rights === y.rights && x.total === y.total && x.unseen === y.unseen && x.syncing === y.syncing && x.syncError === y.syncError && x.selectable === y.selectable; });

const typing = isTyping;

type Mode = "mail" | "calendar" | "contacts" | "tasks";
/** Brevduva's single user needs no sign-in: the app's own token (a cookie the shell sets) is the session. */
export function App() {
  return <MailApp />;
}

/** The app's icon and name; in a desktop app that gives its own (its window's title bar), those. */
function Brand({ name, style }: { name: string; style?: React.CSSProperties }) {
  const own = desktop?.native;
  return <div className="brand" style={style}><img className="brand-icon" src={own?.appIcon || "/brand/icon.svg"} alt="" /><span>{own?.appName || name}</span></div>;
}
/** An empty place a desktop app fills with a control of its own. React renders nothing into it, ever, so what the app puts
 * there stays (memo: it is never rendered again). */
const DesktopSlot = memo(function DesktopSlot({ name }: { name: string }) { return <span data-ncmail-slot={name} />; });

function MailApp() {
  const hint = useHints();
  // Start from what we saw last time (instant), then refresh in the background.
  const [boot] = useState(() => {
    const l = lastView();
    const accs = peek<AccountSummary[]>("/accounts");
    const aid = accs?.some((a) => a.id === l.accountId) ? l.accountId! : accs?.[0]?.id ?? null;
    const fl = (aid ? peek<Folder[]>(`/accounts/${aid}/folders`) : undefined) ?? [];
    const fid = acrossAccounts(l.folderId) || fl.some((f) => f.id === l.folderId) ? l.folderId! : fl.find((f) => f.specialUse === "\\Inbox")?.id ?? null;
    return { accs: accs ?? [], aid, fl, fid, known: !!accs };
  });
  const toast = useToast();
  const dialog = useDialog();
  const ctxMenu = useContextMenu();
  const [undoSend] = usePref("undoSend");
  // a reply typed into a notification waits as long as one from the composer (the desktop app sends it: notices.rs)
  useEffect(() => { if (desktop) api("/desktop/notify", { method: "PATCH", body: JSON.stringify({ replyDelay: Math.max(0, Math.min(60, Math.round(undoSend))) }) }).catch(() => {}); }, [undoSend]);
  usePref("dateStyle"); // re-render the views when the date format changes
  const lang = useLang(); // and the language
  const [accounts, setAccounts] = useState<AccountSummary[]>(boot.accs);
  const [loaded, setLoaded] = useState(boot.known);
  const [accountId, setAccountId] = useState<string | null>(boot.aid);
  const [folders, setFolders] = useState<Folder[]>(boot.fl);
  const [folderId, setFolderId] = useState<string | null>(boot.fid);
  const [view, setView] = useState<"mail" | "settings">("mail");
  const [settingsPage, setSettingsPage] = useState<SettingsPage>({ kind: "reading" });
  const [compose, setCompose] = useState<ComposeInit | null>(null);
  const [navOpen, setNavOpen] = useState(false);
  // Mail, the calendar or contacts, remembered for next time
  const [mode, setModeState] = useState<Mode>(() => { const m = localStorage.getItem("ncmail.mode"); return m === "calendar" || m === "contacts" || m === "tasks" ? m : "mail"; });
  const setMode = useCallback((m: Mode) => { setModeState(m); localStorage.setItem("ncmail.mode", m); setNavOpen(false); }, []);
  // Calendar and Contacts are always there next to Mail (in NCMail they were the desktop app's only)
  const views = true;
  const shown: Mode = views ? mode : "mail";
  const [accountBar, setAccountBar] = useState<HTMLElement | null>(null); // above the folders: the account's name (FolderTree)
  const [viewTools, setViewTools] = useState<HTMLElement | null>(null); // the header's place for a view's search and Refresh
  const shownRef = useRef(shown); shownRef.current = shown;
  // changes made offline that the server would not take: said once
  const onPendingFailed = useCallback((list: { action: string; error: string }[]) => {
    for (const f of list) toast({ kind: "error", ttl: 15000, message: t("A change made offline could not be made on the mail server ({action}): {error}", { action: f.action, error: serverText(f.error) }) });
  }, [toast]);
  usePendingChanges(onPendingFailed);
  // the desktop app couldn't keep the data key in the keychain, so it stays in a file: said once (settings.rs)
  useEffect(() => {
    if (!desktop) return;
    api<{ show: boolean }>("/data-key/notice").then((n) => {
      if (!n.show) return;
      toast({ kind: "info", ttl: 60000, message: t("The key that protects your stored passwords is kept in a file in Brevduva's data folder, because this computer's keychain could not be used. Brevduva works as before and tries to move the key into the keychain each time it starts. Until then, anyone with a copy of the data folder could read your stored passwords.") });
      api("/data-key/notice", { method: "POST" }).catch(() => {});
    }).catch(() => {});
  }, [toast]);
  // "Show in calendar" on an invitation: the calendar, at that day
  const [calendarDay, setCalendarDay] = useState<string | null>(null);
  useEffect(() => {
    const h = (e: Event) => { const d = String((e as CustomEvent).detail ?? ""); if (views && /^\d{4}-\d{2}-\d{2}$/.test(d)) { setCalendarDay(`${d}#${Date.now()}`); setMode("calendar"); } };
    window.addEventListener("brevduva:show-date", h);
    return () => window.removeEventListener("brevduva:show-date", h);
  }, [setMode, views]);
  const [help, setHelp] = useState(false);
  const [allFolders, setAllFolders] = useState<Folder[]>([]); // every account's folders, for the unified inbox
  const [scheduled, setScheduled] = useState<ScheduledItem[]>([]);
  const [schedOpen, setSchedOpen] = useState(false);
  const followUps = useFollowUps(); // sent messages waiting for a reply
  const [waitingOpen, setWaitingOpen] = useState(false);

  // ---- search: the box applies typed text after a short pause (typing re-renders only the box); picking a folder ends the search ----
  const searchBox = useRef<SearchHandle>(null);
  const [q, setQ] = useState("");
  const [scope, setScope] = useState<"all" | "folder">("all");
  const [textMode, setTextMode] = useState(false);
  const runSearch = useCallback((v: string) => { searchBox.current?.set(v); setQ(v.trim()); }, []);
  // ---- a window as narrow as a phone (phone.tsx): a title bar the view fills, tabs at the bottom, search behind a button ----
  const phone = usePhone();
  const [phoneBar, setPhoneBar] = useState<HTMLElement | null>(null);
  const [searchOpen, setSearchOpen] = useState(false);
  const headerRef = useRef<HTMLElement>(null);
  // (a search from elsewhere, such as a label's or a saved one, shows its field too)
  const searching = phone && (searchOpen || (shown === "mail" && !!q));
  const shell = useMemo<PhoneShell>(() => ({ bar: phone ? phoneBar : null, searching, setSearching: setSearchOpen }), [phone, phoneBar, searching]);
  useEffect(() => { setSearchOpen(false); }, [shown]);
  useEffect(() => { if (searchOpen && phone) headerRef.current?.querySelector<HTMLInputElement>(".search input")?.focus(); }, [searchOpen, phone]);
  const toMail = useCallback(() => setView("mail"), []);
  useEffect(() => { runSearch(""); }, [accountId, runSearch]);

  usePreload();

  const loadAccounts = useCallback(async () => {
    const list = await cload<AccountSummary[]>("/accounts").catch(() => null);
    if (!list) return; // could not load (for example not signed in yet): say nothing rather than "no accounts"
    setAccounts(list); setLoaded(true);
    setAccountId((cur) => (cur && list.some((a) => a.id === cur) ? cur : list[0]?.id ?? null));
    if (list.length === 0) { setView("settings"); setSettingsPage({ kind: "add" }); }
  }, []);
  useEffect(() => { loadAccounts(); }, [loadAccounts]);

  const wantFolder = useRef<string | null>(null); // a link asked for this folder: select it as soon as the folder list is there
  const [focus, setFocus] = useState<any>(null);
  // after a switch of account, the folder list asked for the one before is let go: only the newest shows
  const [foldersAsk] = useState(latestOnly);
  const loadFolders = useCallback(async () => {
    const n = foldersAsk.start();
    if (!accountId) { setFolders([]); return; }
    const f = await cload<Folder[]>(`/accounts/${accountId}/folders`).catch(() => [] as Folder[]);
    if (!foldersAsk.isLatest(n)) return;
    setFolders((prev) => (sameFolders(prev, f) ? prev : f));
    const want = wantFolder.current && f.some((x) => x.id === wantFolder.current) ? wantFolder.current : null;
    if (want) wantFolder.current = null;
    setFolderId((cur) => want ?? (acrossAccounts(cur) || (cur && f.some((x) => x.id === cur)) ? cur : f.find((x) => x.specialUse === "\\Inbox")?.id ?? f[0]?.id ?? null));
  }, [accountId, foldersAsk]);
  const firstRun = useRef(true);
  useEffect(() => {
    if (firstRun.current) firstRun.current = false; // keep the restored folder on the first run
    else { setFolderId(null); if (accountId) setFolders(peek<Folder[]>(`/accounts/${accountId}/folders`) ?? []); }
    loadFolders();
  }, [loadFolders]);
  useEffect(() => { rememberView({ accountId, folderId }); }, [accountId, folderId]);
  // While the very first sync is still discovering folders, poll until they appear.
  useEffect(() => {
    if (!accountId || folders.length > 0) return;
    api(`/accounts/${accountId}/sync`, { method: "POST" }).catch(() => {}); // first sync was never started (or failed)
    const t = setInterval(loadFolders, 1500);
    return () => clearInterval(t);
  }, [accountId, folders.length, loadFolders]);

  /** Shows a message by its id: its folder, with it open. */
  const openMessage = useCallback(async (id: string) => {
    const m = await api<any>(`/messages/${encodeURIComponent(id)}`).catch(() => null);
    if (!m) { toast({ kind: "error", message: t("That message could not be found.") }); return; }
    wantFolder.current = String(m.folderId);
    setAccountId(m.accountId); setFolderId(String(m.folderId)); setView("mail"); setMode("mail"); setFocus(m);
  }, [toast, setMode]);

  // ---- the desktop app tells us what to open (a mailto: link, a notification, its menu) and that we are ready ----
  useEffect(() => {
    const off = onDesktop("brevduva:navigate", async ({ open }) => {
      // "" is a new message to no one yet (the menu's New Message), an address one from a mailto: link
      if (typeof open?.compose === "string") setCompose({ to: String(open.compose), subject: open.subject ?? "", body: open.body ?? "" });
      // the menu's File → New (⌘N / Ctrl+N): a new one of what the window shows; the menu's Keyboard Shortcuts (⌘/)
      if (open?.new === true) newItem.current();
      if (open?.help === true) setHelp(true);
      // the desktop app's menu: Settings (Cmd+, / Ctrl+,) and Mail, Calendar, Contacts
      if (open?.view === "mail" || open?.view === "calendar" || open?.view === "contacts" || open?.view === "tasks") setMode(open.view);
      if (open?.settings) setView("settings");
      if (open?.message) openMessage(String(open.message));
      // a notification's buttons: Reply to a new message, an event's reminder (opened, or its meeting joined)
      if (typeof open?.reply === "string") {
        const m = await api<any>(`/messages/${encodeURIComponent(open.reply)}`).catch(() => null);
        if (!m) { toast({ kind: "error", message: t("That message could not be found.") }); return; }
        const { replyInit } = await import("./replies.ts");
        // (with what was typed into the notification, when that reply could not be sent)
        setCompose({ ...replyInit(m, accountsRef.current, String(m.accountId), false), lead: typeof open.text === "string" ? open.text : undefined });
      }
      if (typeof open?.event === "string") openEvent.current(open.event, String(open.start ?? ""), open.join === true);
    });
    tellDesktopReady();
    return off;
  }, [toast, setMode]);

  // ---- messages waiting to be sent (undo-send) and ones that failed: a failure is never silent ----
  const reported = useRef(new Set<string>());
  const checkOutbox = useCallback(async () => {
    const list = await api<(ScheduledItem & { status: string; error: string | null })[]>("/outbox").catch(() => []);
    setScheduled(list.filter(inOutbox));
    refreshFollowUps(); // (reminders change with the outbox's event too)
    for (const o of list) {
      // the first time sending failed for a reason that may pass: said once, then it's in the outbox until it goes
      if (o.status === "pending" && o.retry && !reported.current.has(`retry:${o.id}`)) {
        reported.current.add(`retry:${o.id}`);
        toast({ ttl: 12000, message: t("“{subject}” is not sent yet: {error} {retry}.", { subject: o.subject || t("(no subject)"), error: o.error ? serverText(o.error) : t("The server could not be reached."), retry: retryLabel(o) }),
          action: { label: t("Outbox"), run: () => { setMode("mail"); setSchedOpen(true); } } });
      }
      if (o.status !== "failed" || reported.current.has(o.id)) continue;
      reported.current.add(o.id);
      // (the toast's X only hides the toast; this deletes the message, so it asks first)
      toast({ kind: "error", ttl: 20000, message: t("“{subject}” to {to} could not be sent: {error}", { subject: o.subject || t("(no subject)"), to: o.to[0] ?? "?", error: o.error ? serverText(o.error) : t("unknown error") }),
        action: { label: t("Discard…"), run: async () => {
          const ok = await dialog.confirm({ title: t("Discard this message?"), message: t("“{subject}” is deleted without being sent. This cannot be undone.", { subject: o.subject || t("(no subject)") }), confirmLabel: t("Discard message"), danger: true });
          if (!ok) return;
          try { await api(`/outbox/${o.id}`, { method: "DELETE" }); toast({ message: t("Message discarded") }); }
          catch (e: any) { toast({ kind: "error", message: t("Not discarded: {error}", { error: e.message }) }); }
        } } });
    }
  }, [toast, dialog, setMode]);
  useEffect(() => { checkOutbox(); }, [checkOutbox]);

  // ---- live updates: the server pushes an event whenever a sync finished (IMAP IDLE, polling, actions) ----
  const sseTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const vipTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const loadAll = useCallback(async () => {
    if (accounts.length < 2) { setAllFolders([]); return; }
    const lists = await Promise.all(accounts.map((a) => cload<Folder[]>(`/accounts/${a.id}/folders`).catch(() => [] as Folder[])));
    setAllFolders((prev) => { const next = lists.flat(); return sameFolders(prev, next) ? prev : next; });
  }, [accounts]);
  useEffect(() => { loadAll(); }, [loadAll]);
  const live = useRef({ accountId, folderId, loadFolders, checkOutbox, loadAll, accounts, toast });
  live.current = { accountId, folderId, loadFolders, checkOutbox, loadAll, accounts, toast };
  const reconnectEvents = useRef(() => {});
  useEffect(() => {
    let es: EventSource, retry: ReturnType<typeof setTimeout> | undefined, wasDown = false;
    // words the mail server wants you to read (an outage, a full mailbox, a password about to expire), in its own
    // words: each once in this window, whether it came live or before the window was listening
    const alertsSeen = new Set<string>();
    const showAlert = (e: { accountId: string; text?: string }) => {
      const key = `${e.accountId}\n${e.text ?? ""}`;
      if (!e.text || alertsSeen.has(key)) return;
      alertsSeen.add(key);
      const cur = live.current;
      const account = cur.accounts.find((a) => a.id === e.accountId);
      cur.toast({ kind: "info", ttl: 60000, message: t("The mail server of {account} says: {text}", { account: account?.name || account?.email || "", text: e.text }) });
    };
    // coming back to the tab: a stream the browser gave up on is opened again now, not at the next 60-second retry
    reconnectEvents.current = () => { if (es?.readyState === EventSource.CLOSED) { clearTimeout(retry); connect(); } };
    const connect = () => {
      es = new EventSource("/api/events");
      es.onmessage = (m) => {
        const e = JSON.parse(m.data) as { type?: string; accountId: string; folderId?: string; text?: string };
        const cur = live.current;
        if (e.type === "alert") { showAlert(e); return; }
        // a sent message whose copy couldn't go to its sender address's own Sent folder (a shared mailbox's): it is in yours
        if (e.type === "sentCopy") { cur.toast(sentCopyNote(e as SentCopyEvent)); return; }
        window.dispatchEvent(new CustomEvent("brevduva:live", { detail: e })); // (the desktop app's menu bar counts every account's Inbox)
        if (e.type === "outbox") { cur.checkOutbox(); return; }
        if (e.type === "search") { window.dispatchEvent(new CustomEvent("brevduva:search-done", { detail: e })); return; } // the open results may grow
        clearTimeout(vipTimer.current); vipTimer.current = setTimeout(() => { reloadVips().catch(() => {}); }, 500); // (the VIP folder's count)
        if (acrossAccounts(cur.folderId)) { clearTimeout(sseTimer.current); sseTimer.current = setTimeout(() => { live.current.loadFolders(); live.current.loadAll(); }, 300); refreshSoon(); return; }
        if (e.accountId === cur.accountId) {
          clearTimeout(sseTimer.current); sseTimer.current = setTimeout(() => live.current.loadFolders(), 300); // counts / folder list (bursts coalesce)
          if (!e.folderId || e.folderId === cur.folderId) refreshSoon(); // the open list (bursts coalesce too)
        }
      };
      es.onerror = () => {
        wasDown = true; liveEvents.open = false; // (the open list polls meanwhile)
        // The browser gives up on a refused stream (for example 429: too many open windows); try again later ourselves.
        if (es.readyState === EventSource.CLOSED) { clearTimeout(retry); retry = setTimeout(connect, 60_000); }
      };
      es.onopen = () => {
        liveEvents.open = true;
        api<{ accountId: string; text?: string }[]>("/alerts").then((list) => list.forEach(showAlert), () => {});
        if (wasDown) { wasDown = false; live.current.loadFolders(); refreshSoon(); }
      };
    };
    connect();
    return () => { clearTimeout(retry); es.close(); liveEvents.open = false; };
  }, []);

  // ---- Coming back to a tab left alone ----
  // While the tab was hidden, connections to the mail server may have been dropped (by the server, a firewall, the laptop
  // sleeping). Instead of greeting the person with an error from then, check again quietly: reopen the live updates, sync
  // the account and the open folder, and only show a problem that is still there afterwards.
  const [rechecking, setRechecking] = useState(false);
  const recheck = useRef(async () => {});
  recheck.current = async () => {
    const { accountId: acct, folderId: fid } = live.current;
    if (!acct) return;
    setRechecking(true);
    try {
      reconnectEvents.current();
      await api(`/accounts/${acct}/sync`, { method: "POST" }).catch(() => {});
      if (fid && !acrossAccounts(fid)) {
        await api(`/folders/${fid}/sync`, { method: "POST" }).catch(() => {});
        const until = Date.now() + 20_000; // wait for that sync to finish (or give up waiting) before showing its outcome
        while (Date.now() < until) {
          await new Promise((r) => setTimeout(r, 500));
          const f = await api<Folder>(`/folders/${fid}`).catch(() => null);
          if (f && !f.syncing && !f.queued) break;
        }
      }
      await live.current.loadFolders();
      window.dispatchEvent(new Event("brevduva:refresh"));
    } finally { setRechecking(false); }
  };
  useEffect(() => {
    let hiddenAt = document.hidden ? Date.now() : 0;
    const onVisible = () => {
      if (document.hidden) { hiddenAt = Date.now(); return; }
      if (hiddenAt && Date.now() - hiddenAt >= 30_000) recheck.current();
      hiddenAt = 0;
    };
    const onOnline = () => recheck.current();
    const onAsk = () => recheck.current(); // "Try again" on a folder's warning
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("online", onOnline);
    window.addEventListener("brevduva:recheck", onAsk);
    return () => { document.removeEventListener("visibilitychange", onVisible); window.removeEventListener("online", onOnline); window.removeEventListener("brevduva:recheck", onAsk); };
  }, []);

  // Unread count in the tab title.
  const baseTitle = useRef(document.title);
  const inboxUnseen = folders.find((f) => f.specialUse === "\\Inbox")?.unseen ?? 0;
  useEffect(() => { document.title = (inboxUnseen > 0 ? `(${inboxUnseen}) ` : "") + baseTitle.current; }, [inboxUnseen]);

  const { labels, saved } = useLabels(accountId);
  const inboxes = allFolders.filter((f) => f.specialUse === "\\Inbox");
  const unifiedAccount = accountId ?? accounts[0]?.id ?? "", unifiedTotal = inboxes.reduce((n, f) => n + f.total, 0), unifiedUnseen = inboxes.reduce((n, f) => n + f.unseen, 0);
  // the same object while nothing in it changed, so the message list (memo) does not re-render for nothing
  const unifiedFolder = useMemo<Folder>(() => ({ id: "unified", accountId: unifiedAccount, path: "", delimiter: null, name: t("All inboxes"), specialUse: "\\Inbox", selectable: true, syncing: false, syncError: null,
    total: unifiedTotal, unseen: unifiedUnseen }), [unifiedAccount, unifiedTotal, unifiedUnseen, lang]);
  const unifiedOn = folderId === "unified" && accounts.length > 1;
  useEffect(() => { if (folderId === "unified" && loaded && accounts.length < 2) setFolderId(folders.find((f) => f.specialUse === "\\Inbox")?.id ?? null); }, [folderId, accounts.length, loaded, folders]);
  // the VIP smart folder: every account's mail from VIPs, listed as All inboxes is (vips.tsx)
  const vips = useVips();
  const vipOn = folderId === VIP_FOLDER;
  const vipView = useMemo(() => vipFolder(unifiedAccount, vips), [unifiedAccount, vips?.total, vips?.unseen]);
  useEffect(() => { if (vipOn && loaded && vips && !vips.vips.length) setFolderId(folders.find((f) => f.specialUse === "\\Inbox")?.id ?? null); }, [vipOn, vips, loaded, folders]);
    // the smart folders (Starred, Unread across every account): their counts follow the folders' counts
  const smartCounts = useSmartCounts(accounts.length > 1 ? allFolders : folders);
  const smartFolder = useSmartFolder(folderId, unifiedAccount, smartCounts);
  const folder = unifiedOn ? unifiedFolder : vipOn ? vipView : smartFolder ?? folders.find((f) => f.id === folderId);
  const account = accounts.find((a) => a.id === accountId);

  // "Find messages from this sender" and similar ask the search box to run a query
  useEffect(() => { const h = (e: Event) => { runSearch(String((e as CustomEvent).detail ?? "")); setView("mail"); setMode("mail"); }; window.addEventListener("brevduva:search", h); return () => window.removeEventListener("brevduva:search", h); }, [runSearch, setMode]);
  const openFolder = useCallback((id: string) => { setFolderId(id); setView("mail"); runSearch(""); setSearchOpen(false); setNavOpen(false); }, [runSearch]);
  const openCompose = useCallback((i: ComposeInit) => setCompose(i), []);
  // the list's View menu: "More in Settings…"
  useEffect(() => { const h = (e: Event) => { setSettingsPage((e as CustomEvent<SettingsPage>).detail); setView("settings"); }; window.addEventListener("brevduva:open-settings", h); return () => window.removeEventListener("brevduva:open-settings", h); }, []);
  // the accounts to change between, above the folders (the same list and callback while nothing in them changed: FolderTree is a memo)
  const accountChoices = useMemo(() => accounts.map((a) => ({ id: a.id, name: a.name || a.email })), [accounts]);
  const chooseAccount = useCallback((id: string) => { setAccountId(id); setView("mail"); }, []);
  const openAccountSettings = useCallback(() => { const id = live.current.accountId; if (id) setSettingsPage({ kind: "account", id, tab: "account" }); setView("settings"); }, []);
  // a message read or marked unread here: the folder's count changes at once (the server's next event confirms it)
  const adjustUnseen = useCallback((id: string, delta: number) => {
    const fix = (list: Folder[]) => (list.some((f) => f.id === id) ? list.map((f) => (f.id === id ? { ...f, unseen: Math.max(0, f.unseen + delta) } : f)) : list);
    setFolders(fix); setAllFolders(fix);
  }, []);
  const clearFocus = useCallback(() => setFocus(null), []);
  // a saved search goes at once, with Undo (it is made again under the same name); a failure is said, not swallowed
  const deleteSaved = async (s: Saved) => {
    const acct = accountId; if (!acct) return;
    try { await api(`/accounts/${acct}/saved-searches/${s.id}`, { method: "DELETE" }); }
    catch (e: any) { toast({ kind: "error", message: t("“{name}” was not deleted: {error}", { name: s.name, error: e.message }) }); return; }
    await refreshLabels(acct);
    toast({ message: t("Deleted saved search “{name}”", { name: s.name }), action: { label: t("Undo"), run: async () => {
      try { await api(`/accounts/${acct}/saved-searches`, { method: "POST", body: JSON.stringify({ name: s.name, query: s.query }) }); await refreshLabels(acct); }
      catch (e: any) { toast({ kind: "error", message: t("“{name}” could not be restored: {error}", { name: s.name, error: e.message }) }); }
    } } });
  };
  const clearSearch = useCallback(() => runSearch(""), [runSearch]);
  const search = useMemo(() => (q ? { q, scope, text: textMode, onScope: setScope, onText: setTextMode, onClear: clearSearch } : undefined), [q, scope, textMode, clearSearch]);

  // ---- sent: with "undo send" the message waits in the outbox for a few seconds ----
  const onSent = (s: SentInfo) => {
    loadFolders();
    if (s.outboxId) checkOutbox();
    sentToast(toast, s, setCompose);
  };
  // the composer in a window of its own: sent from there, Undo is here (and opens the message here again)
  useComposeWindows(onSent, () => { loadFolders(); refreshSoon(); },
    // a message window archived or deleted its message: said here, with Undo
    (message, undo) => toast({ message, action: undo ? { label: t("Undo"), run: () => undoMove(undo).then(() => { loadFolders(); refreshSoon(); }).catch((e) => toast({ kind: "error", message: e.message })) } : undefined }));

  // ---- the desktop app: the composer and Settings open as windows of their own (popout.ts). Whatever opens them sets
  // compose or view as before; here that becomes a window. Only if no window opens are they shown in this one, or on a
  // phone, where they fill it (and stay here until closed, should the window grow meanwhile). ----
  const [composeHere, setComposeHere] = useState(false);
  const [settingsHere, setSettingsHere] = useState(false);
  const [settingsList, setSettingsList] = useState(false); // on a phone: opened on its list of pages, not on a page
  useEffect(() => {
    if (!compose) { setComposeHere(false); return; }
    if (!ownWindows || composeHere) return;
    if (phone) { setComposeHere(true); return; }
    const w = openWindow({ w: 760, h: 640 });
    if (w && w.show(compose)) setCompose(null);
    else { w?.cancel(); setComposeHere(true); }
  }, [compose, composeHere, phone]);
  useEffect(() => {
    if (view !== "settings") { setSettingsHere(false); setSettingsList(false); return; }
    if (!ownWindows || settingsHere) return;
    if (phone) { setSettingsHere(true); return; }
    if (openSettingsWindow(settingsPage)) setView("mail");
    else setSettingsHere(true);
  }, [view, settingsPage, settingsHere, phone]);
  useSettingsWindow(loadAccounts, (id) => { setAccountId(id); setView("mail"); loadAccounts(); });
  const modeName = t(MODES.find((m) => m.id === shown)!.label);
  const settingsShown = view === "settings" && (!ownWindows || settingsHere);
  const composeShown = !!compose && (!ownWindows || composeHere);

  // ---- keyboard shortcuts that work everywhere (list and message ones live in MailView / Reader) ----
  // leaving Settings with unsaved edits asks first (Esc, the backdrop, the close button)
  const closeSettings = useCallback(async () => { if (await confirmDiscard(dialog)) setView("mail"); }, [dialog]);
  useEffect(() => {
    if (view !== "settings") return;
    const h = (e: KeyboardEvent) => { if (e.key === "Escape" && !e.defaultPrevented) closeSettings(); };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [view, closeSettings]);
  // File → New in the desktop app's menu says what ⌘N makes here (New Message, New Event…)
  useEffect(() => { desktop?.setView?.(shown); }, [shown]);
  const newItem = useRef(() => {});
  newItem.current = () => {
    const now = shownRef.current;
    if (now === "calendar") setCalendarAsk({ n: Date.now(), create: true });
    else if (now === "contacts" || now === "tasks") window.dispatchEvent(new CustomEvent("brevduva:new", { detail: now }));
    else if (accountsRef.current.length) { setView("mail"); setCompose({ accountId: live.current.accountId ?? undefined }); }
    else toast({ kind: "error", message: t("Add a mail account first.") });
  };
  // the one key handler (commands.ts), and what can be asked for anywhere: by a key or in the command palette
  useEffect(() => installKeys(), []);
  const [palette, setPalette] = useState(false);
  const goSpecial = (su: string) => { const f = live.current.accountId ? folderBySpecial(su) : undefined; return { ok: !!f, run: () => { if (f) { setMode("mail"); openFolder(f.id); } } }; };
  useActions("app", () => ({
    palette: { ok: true, run: () => setPalette(true) },
    help: { ok: true, run: () => setHelp(true) },
    undo: { ok: true, run: () => { runLastUndo(); } },
    // "c" creates what the view holds: a message here, an event or a contact in those views (they handle it themselves)
    // (not without a mail account: "New message" is disabled then too)
    compose: { ok: shownRef.current === "mail" && accountsRef.current.length > 0, run: () => setCompose({ accountId: live.current.accountId ?? undefined }) },
    search: { ok: shownRef.current === "mail" && accountsRef.current.length > 0, run: () => { setView("mail"); setSearchOpen(phone); document.querySelector<HTMLInputElement>(".header .search input")?.focus(); } },
    // (not in Calendar, where g goes to a date: shortcuts.ts notIn)
    ...(shownRef.current === "calendar" ? {} : {
      goInbox: goSpecial("\\Inbox"), goSent: goSpecial("\\Sent"), goDrafts: goSpecial("\\Drafts"), goArchive: goSpecial("\\Archive"), goTrash: goSpecial("\\Trash"), goJunk: goSpecial("\\Junk"),
    }),
    goMail: { ok: shownRef.current !== "mail", run: () => { setMode("mail"); setView("mail"); } },
    goCalendar: { ok: views && shownRef.current !== "calendar", run: () => { setMode("calendar"); setView("mail"); } },
    goContacts: { ok: views && shownRef.current !== "contacts", run: () => { setMode("contacts"); setView("mail"); } },
    goTasks: { ok: views && shownRef.current !== "tasks", run: () => { setMode("tasks"); setView("mail"); } },
    goSettings: { ok: true, run: () => { setSettingsList(true); setView("settings"); } },
    readingPane: { ok: shownRef.current === "mail", label: getPref("readingPane") === "off" ? t("Show the reading pane") : t("Hide the reading pane"),
      run: () => setPref("readingPane", getPref("readingPane") === "off" ? "right" : "off") },
  }));
  // ---- a desktop app's menu-bar icon: what it shows, and what is picked there ----
  const menuBar = useMenuBar(accounts, loaded, folders);
  const [calendarAsk, setCalendarAsk] = useState<{ n: number; open?: CalEvent; create?: boolean } | null>(null);
  const clearCalendarAsk = useCallback(() => setCalendarAsk(null), []);
  // an event from the menu bar or a reminder: opened in the calendar, or its meeting joined. One outside the menu bar's
  // days (a reminder days ahead) is looked for around its start.
  const openEvent = useRef(async (_id: string, _start: string, _join: boolean) => {});
  openEvent.current = async (id, start, join) => {
    let e = await menuBar.event(id);
    const at = Date.parse(start);
    if (!e && !Number.isNaN(at)) {
      const day = 86_400_000, from = new Date(at - day).toISOString(), to = new Date(at + day).toISOString();
      const r = await api<{ events: CalEvent[] }>(`/calendar/events?from=${encodeURIComponent(from)}&to=${encodeURIComponent(to)}`).catch(() => null);
      e = r?.events.find((x) => x.id === id) ?? null;
    }
    if (!e) { toast({ kind: "error", message: t("That event could not be found. It may have been moved or deleted.") }); return; }
    if (join) {
      const j = joinable(e, ncBaseUrls());
      if (!j) toast({ kind: "error", message: t("“{title}” has no meeting link.", { title: e.title }) });
      else if ("talk" in j) openTalk(j.talk, toast, e.title);
      else openMeeting(j.url);
      return;
    }
    if (!views) return;
    const s = new Date(e.start), day = `${s.getFullYear()}-${String(s.getMonth() + 1).padStart(2, "0")}-${String(s.getDate()).padStart(2, "0")}`;
    setCalendarDay(`${day}#${Date.now()}`); setMode("calendar"); setCalendarAsk({ n: Date.now(), open: e });
  };
  useMenuBarActions(async (a) => {
    if (a.kind === "compose") {
      if (accountsRef.current.length) setCompose({ accountId: live.current.accountId ?? undefined }); else toast({ kind: "error", message: t("Add a mail account first.") });
    } else if (a.kind === "inbox") {
      if (!accountsRef.current.some((x) => x.id === a.accountId)) return;
      const inbox = menuBar.inbox(a.accountId);
      setMode("mail");
      if (a.accountId === live.current.accountId) { const f = inbox ?? folderBySpecial("\\Inbox")?.id; if (f) openFolder(f); else setView("mail"); }
      else { wantFolder.current = inbox; setAccountId(a.accountId); setView("mail"); runSearch(""); }
    } else if (a.kind === "new-event") {
      if (!views) return;
      setMode("calendar"); setCalendarAsk({ n: Date.now(), create: true });
    } else if (a.kind === "event" || a.kind === "join") {
      await openEvent.current(a.id, "", a.kind === "join");
    }
  });
  // the command palette's folders (every account's), and what picking one of its places does
  const paletteFolders = useMemo<PaletteFolder[]>(() => {
    const list = accounts.length > 1 && allFolders.length ? allFolders : folders;
    const name = (id: string) => { const a = accounts.find((x) => x.id === id); return accounts.length > 1 ? a?.name || a?.email : undefined; };
    return sortFolders(list.filter((f) => f.selectable)).map((f) => ({ id: f.id, accountId: f.accountId, path: folderPath(f), account: name(f.accountId), icon: folderIcon(f.specialUse) }));
  }, [accounts, allFolders, folders, lang]);
  const closePalette = useCallback(() => setPalette(false), []);
  const paletteFolder = useCallback((f: PaletteFolder) => {
    setMode("mail");
    if (f.accountId === live.current.accountId) openFolder(f.id);
    else { wantFolder.current = f.id; setAccountId(f.accountId); setView("mail"); runSearch(""); }
  }, [openFolder, setMode, runSearch]);
  const paletteSearch = useCallback((query: string) => { setScope("all"); runSearch(query); setView("mail"); setMode("mail"); }, [runSearch, setMode]);
  const paletteWrite = useCallback((name: string, email: string) => {
    if (!accountsRef.current.length) { toast({ kind: "error", message: t("Add a mail account first.") }); return; }
    setCompose({ to: name ? `"${name.replace(/"/g, "")}" <${email}>` : email, accountId: live.current.accountId ?? undefined });
  }, [toast]);
  const foldersRef = useRef(folders); foldersRef.current = folders;
  const accountsRef = useRef(accounts); accountsRef.current = accounts;
  const folderBySpecial = (su: string) => foldersRef.current.find((f) => f.specialUse === su);

  return (
    <PhoneShellProvider value={shell}>
    <div className={`app${phone && views ? " has-tabs" : ""}`}>
      {/* first in the tab order, shown when focused: past the search tips and the folders, straight to the list */}
      <button type="button" className="skip-link" onClick={() => {
        const list = document.querySelector<HTMLElement>(`[aria-label="${t("Messages")}"]`);
        (list?.querySelector<HTMLElement>("button.msg.active") ?? list?.querySelector<HTMLElement>("button.msg"))?.focus();
      }}>{t("Skip to messages")}</button>
      {/* the desktop app's own title bar on a Mac: the window is dragged by it (Electron reads the CSS, Tauri this attribute) */}
      <header ref={headerRef} className={`header${searching ? " searching" : ""}`} data-tauri-drag-region={desktop?.native?.chrome ? "deep" : undefined}>
        <IconButton icon="menu" label={t("Menu")} className="menu-btn" onClick={() => setNavOpen((o) => !o)} />
        {phone && <>
          <IconButton icon="chevronLeft" size={20} label={t("Close search")} className="phone-search-close" onClick={() => { setSearchOpen(false); if (shown === "mail") runSearch(""); }} />
          <div className="phone-bar" ref={setPhoneBar} />
          <b className="phone-title">{modeName}</b>
        </>}
        <Brand name={modeName} />
        {views && !phone && <div className="seg mode-switch" role="group" aria-label={t("Mail, calendar, contacts or tasks")}>
          {MODES.map((m) => <button key={m.id} className={mode === m.id ? "on" : ""} aria-pressed={mode === m.id} onClick={() => setMode(m.id)}><Icon name={m.icon} size={14} /> {t(m.label)}</button>)}
        </div>}
        {shown === "mail" && accounts.length > 0 && <SearchBox ref={searchBox} onQuery={setQ} onEdit={toMail} />}
        {/* Every view puts its Refresh here, after the search (Calendar and Contacts their search too) */}
        <div className="view-tools" ref={setViewTools} style={{ display: "contents" }} />
        <div className="header-actions">
          {desktop && <DesktopSlot name="header-end" />}
          <IconButton icon="help" label={t("Keyboard shortcuts")} hint={hint("help")} onClick={() => setHelp(true)} size={17} />
        </div>
      </header>
      {shown === "calendar" ? (
        <div className={`layout${navOpen ? " nav-open" : ""}`}>
          <Suspense fallback={<main className="content"><p className="hint">{t("Loading…")}</p></main>}>
            <CalendarApp tools={viewTools} onOpenMessage={openMessage} showDay={calendarDay} ask={calendarAsk} onAsked={clearCalendarAsk} onCompose={(to, subject) => { if (accounts.length) setCompose({ to, subject, accountId: accountId ?? undefined }); else toast({ kind: "error", message: t("Add a mail account first.") }); }} navOpen={navOpen} onCloseNav={() => setNavOpen(false)} onManage={() => { setSettingsPage({ kind: "dav" }); setView("settings"); setNavOpen(false); }} />
          </Suspense>
        </div>
      ) : shown === "tasks" ? (
        <div className={`layout${navOpen ? " nav-open" : ""}`}>
          <Suspense fallback={<main className="content"><p className="hint">{t("Loading…")}</p></main>}>
            <TasksApp tools={viewTools} navOpen={navOpen} onCloseNav={() => setNavOpen(false)} onManage={() => { setSettingsPage({ kind: "dav" }); setView("settings"); setNavOpen(false); }} onOpenMessage={openMessage} />
          </Suspense>
          <div className="scrim" onClick={() => setNavOpen(false)} />
        </div>
      ) : shown === "contacts" ? (
        <div className={`layout${navOpen ? " nav-open" : ""}`}>
          <Suspense fallback={<main className="content"><p className="hint">{t("Loading…")}</p></main>}>
            <ContactsApp tools={viewTools} navOpen={navOpen} onCloseNav={() => setNavOpen(false)} onManage={() => { setSettingsPage({ kind: "dav" }); setView("settings"); setNavOpen(false); }}
              onCompose={(to, note) => { if (accounts.length) setCompose({ to, note, accountId: accountId ?? undefined }); else toast({ kind: "error", message: t("Add a mail account first.") }); }} />
          </Suspense>
          <div className="scrim" onClick={() => setNavOpen(false)} />
        </div>
      ) : (
      <div className={`layout${navOpen ? " nav-open" : ""}`}>
        <nav className="nav mail-nav" aria-label={t("Folders")}>
          <button className="btn primary new" data-compose disabled={!accounts.length} onClick={() => { setCompose({ accountId: accountId ?? undefined }); setNavOpen(false); }}>
            <Icon name="compose" size={16} /> {t("New message")}
          </button>
          {(accounts.length > 1 || scheduled.length > 0 || followUps.length > 0) && (
            <div className="nav-views" aria-label={t("Across all accounts")}>
              {accounts.length > 1 && <button className={`nav-item${unifiedOn ? " active" : ""}${unifiedFolder.unseen > 0 ? " unread" : ""}`} onClick={() => openFolder("unified")}><Icon name="inbox" size={16} /><span className="nav-name">{t("All inboxes")}</span>{unifiedFolder.unseen > 0 && <span className="nav-count">{fmtNumber(unifiedFolder.unseen)}</span>}</button>}
              {scheduled.length > 0 && <button className="nav-item" onClick={() => { setSchedOpen(true); setNavOpen(false); }}><Icon name={scheduled.some((o) => o.status === "failed" || o.retry) ? "alert" : "clock"} size={16} /><span className="nav-name">{scheduled.some((o) => o.status === "failed" || o.retry) ? t("Outbox") : t("Scheduled")}</span><span className="nav-count">{fmtNumber(scheduled.length)}</span></button>}
              {followUps.length > 0 && <button className="nav-item" onClick={() => { setWaitingOpen(true); setNavOpen(false); }}><Icon name="bell" size={16} /><span className="nav-name">{t("Waiting for reply")}</span><span className="nav-count">{fmtNumber(followUps.length)}</span></button>}
            </div>
          )}
          <SmartFolders activeId={folderId} counts={smartCounts} onOpen={(id) => { openFolder(id); setNavOpen(false); }} />
          <div className="nav-account" ref={setAccountBar} />
          <div className="nav-scroll">
            {accountId && <FolderTree folders={folders} accountId={accountId} activeId={folderId} onSelect={openFolder} onMoved={loadFolders} canShare={accounts.find((x) => x.id === accountId)?.supportsAcl}
              heading={account ? account.name || account.email : undefined} headingTitle={account?.email} headingSlot={accountBar} accounts={accountChoices} onAccount={chooseAccount} onAccountSettings={openAccountSettings} />}
            {labels.length > 0 && <div className="nav-heading">{t("Labels")}</div>}
            {labels.map((l) => <button key={l.slug} className={`nav-item${q === `label:${l.slug}` ? " active" : ""}`} aria-current={q === `label:${l.slug}` ? "true" : undefined} onContextMenu={(e) => ctxMenu(e, [{ label: t("Show messages"), icon: "search", onClick: () => { runSearch(`label:${l.slug}`); setView("mail"); } }, { label: t("Edit labels…"), icon: "tag", onClick: () => { setSettingsPage({ kind: "account", id: accountId!, tab: "labels" }); setView("settings"); } }])} onClick={() => { runSearch(`label:${l.slug}`); setView("mail"); setNavOpen(false); }}><span className="dot" style={{ "--own": l.color } as React.CSSProperties} /><span className="nav-name">{l.name}</span></button>)}
            {saved.length > 0 && <div className="nav-heading">{t("Saved searches")}</div>}
            {saved.map((s) => (
              <div key={s.id} className="nav-row" onContextMenu={(e) => ctxMenu(e, [{ label: t("Run this search"), icon: "search", onClick: () => { runSearch(s.query); setView("mail"); } }, { label: t("Delete saved search"), icon: "trash", danger: true, onClick: () => deleteSaved(s) }])}>
                <button className={`nav-item${q === s.query.trim() ? " active" : ""}`} aria-current={q === s.query.trim() ? "true" : undefined} onClick={() => { runSearch(s.query); setView("mail"); setNavOpen(false); }}><Icon name="search" size={16} /><span className="nav-name">{s.name}</span></button>
                <button className="nav-x" aria-label={t("Delete saved search {name}", { name: s.name })} title={t("Delete saved search")} onClick={() => deleteSaved(s)}><Icon name="x" size={13} /></button>
              </div>
            ))}
          </div>
          <div className="nav-footer">
            <button className="nav-item" data-settings onClick={() => {
              setSettingsList(true); setView("settings"); setNavOpen(false);
              // open on the account being used, so "its settings" is one click away
              if (settingsPage.kind === "reading" && accountId) setSettingsPage({ kind: "account", id: accountId, tab: "account" });
            }}><Icon name="settings" size={16} /><span className="nav-name">{t("Account & settings")}</span></button>
          </div>
        </nav>
        <Resizer cssVar="--nav-w" storageKey="ncmail.w.nav" min={200} max={440} label={t("Resize folder column")} />
        <div className="scrim" onClick={() => setNavOpen(false)} />
        {loaded && accounts.length === 0 ? (
          // setup was closed before an account was added: say so, rather than a list that never loads
          <main className="content"><div className="content-inner no-account">
            <EmptyState icon="mail" title={t("No mail account yet")} text={t("Add your mail account to read and send mail here. Calendars and contacts can be connected on their own, under Calendars and contacts.")}
              action={<button className="btn primary" onClick={() => { setSettingsPage({ kind: "add" }); setView("settings"); }}>{t("Add account")}</button>} />
          </div></main>
        ) : !folder ? (
          <main className="content"><div className="content-inner"><Skeleton label={loaded ? t("Loading folders") : t("Loading")} lines={4} /></div></main>
        ) : (
          <MailView key={folder.id} rechecking={rechecking} focus={focus} onFocused={clearFocus} folder={folder} folders={unifiedOn || vipOn || (smartFolder && allFolders.length) ? allFolders : folders} accounts={accounts} onFolderUpdate={loadFolders} onUnseen={adjustUnseen} onCompose={openCompose} search={search} tools={viewTools} />
        )}
      </div>
      )}
      {phone && views && <nav className="phone-tabs" aria-label={t("Mail, calendar, contacts or tasks")}>
        {MODES.map((m) => <button key={m.id} className={mode === m.id ? "on" : ""} aria-current={mode === m.id ? "page" : undefined} onClick={() => { setMode(m.id); setNavOpen(false); }}><Icon name={m.icon} size={20} /><span>{t(m.label)}</span></button>)}
      </nav>}
      {settingsShown && (
        <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && closeSettings()}>
          <div className="modal settings-modal" role="dialog" aria-label={t("Settings")}>
            <IconButton icon="x" label={t("Close settings")} hint="Esc" size={18} className="settings-close" onClick={closeSettings} />
            <Suspense fallback={<div className="settings"><p className="hint" style={{ padding: 24 }}>{t("Loading…")}</p></div>}>
              <Settings startAtList={settingsList} onClose={closeSettings} accounts={accounts} page={settingsPage} onPage={setSettingsPage} onChanged={loadAccounts}
                onAdded={(a) => { setAccountId(a.id); setView("mail"); loadAccounts(); }}
                onRemoved={() => { setSettingsPage({ kind: "reading" }); loadAccounts(); }} />
            </Suspense>
          </div>
        </div>
      )}
      {composeShown && compose && <Suspense fallback={null}><Compose accounts={accounts} init={compose} undoSeconds={undoSend} onSent={onSent} onClose={() => setCompose(null)} onChanged={loadFolders} popOut={canPopOut} /></Suspense>}
      {schedOpen && <Scheduled items={scheduled} onChange={checkOutbox} onClose={() => setSchedOpen(false)} />}
      {waitingOpen && <WaitingReply items={followUps} onOpen={openMessage} onClose={() => setWaitingOpen(false)} />}
      {help && <Help views={views} onClose={() => setHelp(false)} />}
      <CrashNotice />
      {palette && <Palette onClose={closePalette} folders={paletteFolders} labels={labels} saved={saved} accountId={accountId}
        onFolder={paletteFolder} onSearch={paletteSearch} onWrite={paletteWrite} />}
    </div>
    </PhoneShellProvider>
  );
}
