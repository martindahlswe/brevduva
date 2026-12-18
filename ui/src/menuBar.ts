import { useEffect, useRef } from "react";
import type { AccountSummary } from "@brevduva/shared";
import type { Folder } from "./api.ts";
import { load as cload } from "./cache.ts";
import type { CalEvent } from "./Calendar.tsx";
import { desktop, type MenuBarAction, type MenuBarState } from "./embed.ts";
import { ncBaseUrls, useNc } from "./nc.ts";
import { menuBarRange, menuBarState } from "./menuBarState.ts";

/**
 * Feeds a desktop app's menu-bar (tray) icon (its state: menuBarState.ts), whatever view is open, Calendar never opened
 * included: every account's Inbox unread count (again when the server says a sync finished) and today's and tomorrow's
 * events (again after the calendar loaded or changed, and every few minutes). Sent when it changes and at least every few
 * minutes. Only the main window feeds it (a composer in a window of its own is another page, without this).
 */
const EVENTS_EVERY = 3 * 60_000;
const SEND_EVERY = 4 * 60_000; // the contract: at least every 5 minutes

export interface MenuBarFeed {
  /** an event in the menu bar, as the calendar has it (fetched again when not known any more) */
  event: (id: string) => Promise<CalEvent | null>;
  /** an account's Inbox, when its folders are known */
  inbox: (accountId: string) => string | null;
}

async function fetchEvents(): Promise<CalEvent[]> {
  const { from, to } = menuBarRange(new Date());
  const r = await cload<{ events: CalEvent[] }>(`/calendar/events?from=${encodeURIComponent(from.toISOString())}&to=${encodeURIComponent(to.toISOString())}`);
  return r.events;
}

/** `current`: the open account's folders, which the page keeps up to date (a message read here counts at once). */
export function useMenuBar(accounts: AccountSummary[], loaded: boolean, current: Folder[]): MenuBarFeed {
  const on = !!desktop?.setMenuBar;
  const nc = useNc();
  const data = useRef({ inboxes: new Map<string, { f: Folder; at: number }>(), events: null as CalEvent[] | null, accounts, current, currentAt: 0, base: ncBaseUrls(nc), loaded });
  data.current.accounts = accounts; data.current.current = current; data.current.base = ncBaseUrls(nc); data.current.loaded = loaded;
  const sent = useRef({ json: "", at: 0 });
  const send = useRef(() => {});
  send.current = () => {
    const d = data.current;
    if (!on || !d.loaded || d.events === null) return; // nothing to show yet: the app keeps the null it was sent
    // the open account's Inbox as the page has it, when that is newer than what was asked here
    const inboxes = new Map([...d.inboxes].map(([id, x]) => [id, x.f]));
    for (const f of d.current) if (f.specialUse === "\\Inbox" && d.currentAt >= (d.inboxes.get(f.accountId)?.at ?? 0)) inboxes.set(f.accountId, f);
    const state: MenuBarState = menuBarState(d.accounts, [...inboxes.values()], d.events, d.base, new Date());
    const json = JSON.stringify(state);
    if (json === sent.current.json && Date.now() - sent.current.at < SEND_EVERY) return;
    sent.current = { json, at: Date.now() };
    desktop!.setMenuBar!(state);
  };

  // every account's Inbox: at start, when the accounts change and when the server says one synced
  const loadInboxes = useRef(async (only?: string) => {
    const list = data.current.accounts.filter((a) => !only || a.id === only);
    await Promise.all(list.map(async (a) => {
      const f = await cload<Folder[]>(`/accounts/${a.id}/folders`).catch(() => null);
      const inbox = f?.find((x) => x.specialUse === "\\Inbox");
      if (inbox) data.current.inboxes.set(a.id, { f: inbox, at: Date.now() });
    }));
    const ids = new Set(data.current.accounts.map((a) => a.id));
    for (const id of data.current.inboxes.keys()) if (!ids.has(id)) data.current.inboxes.delete(id);
    send.current();
  });
  const accountKey = accounts.map((a) => `${a.id}:${a.name}:${a.email}`).join();
  useEffect(() => { if (on && loaded) loadInboxes.current(); }, [on, loaded, accountKey]);
  useEffect(() => { data.current.currentAt = Date.now(); if (on) send.current(); }, [on, current]);
  useEffect(() => {
    if (!on) return;
    const timers = new Map<string, ReturnType<typeof setTimeout>>();
    const synced = (e: Event) => {
      const id = String((e as CustomEvent).detail?.accountId ?? "");
      if (!id || (e as CustomEvent).detail?.type === "outbox" || (e as CustomEvent).detail?.type === "search" || (e as CustomEvent).detail?.type === "alert") return;
      clearTimeout(timers.get(id));
      timers.set(id, setTimeout(() => loadInboxes.current(id), 500)); // bursts of syncs: once
    };
    window.addEventListener("brevduva:live", synced);
    return () => { window.removeEventListener("brevduva:live", synced); timers.forEach(clearTimeout); };
  }, [on]);

  // the events: at start, after the calendar loaded or changed something, every few minutes and when the window comes back
  const loadEvents = useRef(async () => {
    try { data.current.events = await fetchEvents(); } catch { if (data.current.events === null) data.current.events = []; }
    send.current();
  });
  useEffect(() => {
    if (!on) return;
    loadEvents.current();
    let soon: ReturnType<typeof setTimeout> | undefined;
    const changed = () => { clearTimeout(soon); soon = setTimeout(() => loadEvents.current(), 1000); };
    const every = setInterval(() => loadEvents.current(), EVENTS_EVERY);
    const tick = setInterval(() => send.current(), 60_000); // an event that ended goes, and the state is sent again now and then
    window.addEventListener("brevduva:calendar-loaded", changed);
    window.addEventListener("focus", changed);
    return () => {
      clearTimeout(soon); clearInterval(every); clearInterval(tick);
      window.removeEventListener("brevduva:calendar-loaded", changed); window.removeEventListener("focus", changed);
      desktop?.setMenuBar?.(null); sent.current = { json: "", at: 0 }; // signed out (the page shows no mail any more)
    };
  }, [on]);
  useEffect(() => { if (on) send.current(); }, [on, ncBaseUrls(nc).join(" ")]);

  return useRef<MenuBarFeed>({
    event: async (id) => {
      const known = data.current.events?.find((e) => e.id === id);
      if (known) return known;
      await loadEvents.current();
      return data.current.events?.find((e) => e.id === id) ?? null;
    },
    inbox: (accountId) => data.current.inboxes.get(accountId)?.f.id ?? data.current.current.find((f) => f.accountId === accountId && f.specialUse === "\\Inbox")?.id ?? null,
  }).current;
}

let handler: ((a: MenuBarAction) => void) | null = null;
let registered = false;
/** What to do when something in the menu bar is picked (registered with the desktop app once; the latest handler runs). */
export function useMenuBarActions(fn: (a: MenuBarAction) => void) {
  handler = fn;
  useEffect(() => {
    if (registered || !desktop?.onMenuBarAction) return;
    registered = true;
    desktop.onMenuBarAction((a) => handler?.(a));
  }, []);
}
