import { useEffect, useRef } from "react";
import { api } from "./api.ts";
import type { ComposeInit, SentInfo } from "./Compose.tsx";
import type { useToast } from "./ui.tsx";
import type { SettingsPage } from "./Settings.tsx";
import { desktop } from "./embed.ts";
import { t } from "./i18n.ts";

/**
 * The composer in a window of its own ("Open in a new window"). The app saves the draft, puts what is being written in
 * localStorage under a one-time token and opens `<the app's page>?compose=<token>`, which shows only the composer
 * (ComposeWindow.tsx). That window tells the app when it sent something or changed a draft, over a BroadcastChannel; the
 * app then shows "Sending…" with Undo, as for the composer inside it, and reloads its lists.
 */
export const canPopOut = typeof BroadcastChannel !== "undefined";
/**
 * The desktop app: the composer and Settings always open as windows of their own, never inside the main window (the
 * main window shows them there only if a window can't be opened).
 */
export const ownWindows = !!desktop && canPopOut;
const KEY = "ncmail.popout.";
const CHANNEL = "ncmail.compose";
/** The window's name: one window per message, and a second press does not open another (the composer closes). */
const name = (token: string) => `ncmail-compose-${token}`;

export type Note = { type: "sent"; id: string; info: SentInfo } | { type: "ack"; id: string } | { type: "changed" } | { type: "handoff"; token: string }
  // a message window archived, moved or deleted its message and closed: the app says so, with Undo
  | { type: "done"; message: string; undo: string | null };

/**
 * The window first, at once (a browser opens a window only right after a click), on its final address (the desktop app
 * opens a window of its own only for the app's address); the message follows once its draft is saved.
 */
export function openWindow(size: { w: number; h: number }) {
  const token = crypto.randomUUID();
  const url = new URL(location.href);
  url.search = `?compose=${token}`; url.hash = "";
  const w = window.open(url.toString(), name(token), `popup,width=${Math.round(size.w)},height=${Math.round(size.h)}`);
  return w && {
    /** Hand the message over to the window. */
    show(init: ComposeInit) {
      try { localStorage.setItem(KEY + token, JSON.stringify(init)); } catch { return false; }
      const ch = channel(); ch.postMessage({ type: "handoff", token } satisfies Note); ch.close();
      return true;
    },
    cancel() { w.close(); },
  };
}

/** In the window: the message it was opened for, once it is handed over (null if it never comes, or after a reload). */
export function takeHandoff(token: string, wait = 20_000): Promise<ComposeInit | null> {
  const take = (): ComposeInit | null | undefined => {
    try {
      const v = localStorage.getItem(KEY + token);
      if (v == null) return undefined;
      localStorage.removeItem(KEY + token);
      return JSON.parse(v);
    } catch { return null; }
  };
  const now = take();
  if (now !== undefined) return Promise.resolve(now);
  return new Promise((resolve) => {
    const ch = channel();
    const done = (v: ComposeInit | null) => { clearTimeout(t); ch.close(); window.removeEventListener("storage", look); resolve(v); };
    const look = () => { const v = take(); if (v !== undefined) done(v); };
    const t = setTimeout(() => done(null), wait);
    ch.onmessage = (e: MessageEvent<Note>) => { if (e.data.type === "handoff" && e.data.token === token) look(); };
    window.addEventListener("storage", look);
  });
}

export const channel = () => new BroadcastChannel(CHANNEL);

/**
 * In the window: tells the app a message was sent, so it shows "Sending…" with Undo. Resolves true when the app answered
 * (the window can close), false when no app window is open to show it (the window shows it itself).
 */
export function tellSent(info: SentInfo): Promise<boolean> {
  const ch = channel(), id = crypto.randomUUID();
  return new Promise((resolve) => {
    const t = setTimeout(() => { ch.close(); resolve(false); }, 800);
    ch.onmessage = (e: MessageEvent<Note>) => { if (e.data.type === "ack" && e.data.id === id) { clearTimeout(t); ch.close(); resolve(true); } };
    ch.postMessage({ type: "sent", id, info } satisfies Note);
  });
}
export function tellChanged() { const ch = channel(); ch.postMessage({ type: "changed" } satisfies Note); ch.close(); }

/** In a message window: what it did to its message before it closed, for the app to say (with Undo). */
export function tellDone(message: string, undo: string | null) { const ch = channel(); ch.postMessage({ type: "done", message, undo } satisfies Note); ch.close(); }

/** In the app: listens to the composer windows (and the message windows). */
export function useComposeWindows(onSent: (s: SentInfo) => void, onChanged: () => void, onDone?: (message: string, undo: string | null) => void) {
  const live = useRef({ onSent, onChanged, onDone });
  live.current = { onSent, onChanged, onDone };
  useEffect(() => {
    if (!canPopOut) return;
    const ch = channel();
    ch.onmessage = (e: MessageEvent<Note>) => {
      const m = e.data;
      if (m.type === "sent") { ch.postMessage({ type: "ack", id: m.id } satisfies Note); live.current.onSent(m.info); live.current.onChanged(); }
      else if (m.type === "changed") live.current.onChanged();
      else if (m.type === "done") { live.current.onChanged(); live.current.onDone?.(m.message, m.undo); }
    };
    return () => ch.close();
  }, []);
}

// ---- a message in a window of its own: `<the app's page>?message=<id>` shows only that message (MessageWindow.tsx).
// One window per message: opening it again brings the open one to the front. ----

/** Opens the message in its own window. False if no window could be opened. */
export function openMessageWindow(id: string): boolean {
  const url = new URL(location.href);
  url.search = `?message=${encodeURIComponent(id)}`; url.hash = "";
  return !!window.open(url.toString(), `ncmail-message-${id}`, "popup,width=900,height=760");
}

/** "Sending…" with Undo (or "Message sent"), the same in the app and in a composer window. Undo opens the message again. */
export function sentToast(toast: ReturnType<typeof useToast>, s: SentInfo, reopen: (init: ComposeInit) => void) {
  if (!s.outboxId) { toast({ message: t("Message sent"), kind: "success", ttl: 3500 }); return 3500; }
  const ttl = s.scheduledFor ? 8000 : Math.max(3, s.delay) * 1000;
  toast({
    message: s.scheduledFor ? t("Scheduled for {when}", { when: s.scheduledFor }) : t("Sending…"), kind: "success", ttl,
    action: { label: t("Undo"), run: async () => {
      try { await api(`/outbox/${s.outboxId}/cancel`, { method: "POST" }); reopen(s.snapshot); toast({ message: t("Sending cancelled. Your message is open again."), ttl: 4000 }); }
      catch { toast({ message: t("Too late: the message was already sent."), kind: "error" }); }
    } },
  });
  return ttl;
}

// ---- Settings as a window of its own (desktop app): `<the app's page>?settings=<page>` shows only Settings
// (SettingsWindow.tsx). One window: opening Settings again shows the page asked for in the window already open. ----

const SETTINGS_CHANNEL = "ncmail.settings";
export type SettingsNote =
  | { type: "show"; page: SettingsPage } // the app → the window: show this page (and come to the front)
  | { type: "changed" } // the window → the app: accounts changed (added, edited, removed)
  | { type: "added"; id: string }; // the window → the app: this account was added, show it
export const settingsChannel = () => new BroadcastChannel(SETTINGS_CHANNEL);
let settingsWin: Window | null = null;

/** Opens Settings at `page` in its window (or shows it in the open one). False if no window could be opened. */
export function openSettingsWindow(page: SettingsPage): boolean {
  if (settingsWin && !settingsWin.closed) {
    const ch = settingsChannel(); ch.postMessage({ type: "show", page } satisfies SettingsNote); ch.close();
    return true;
  }
  const url = new URL(location.href);
  url.search = `?settings=${encodeURIComponent(JSON.stringify(page))}`; url.hash = "";
  settingsWin = window.open(url.toString(), "ncmail-settings", "popup,width=1080,height=740");
  return !!settingsWin;
}

/** In the app: what the Settings window changed. */
export function useSettingsWindow(onChanged: () => void, onAdded: (id: string) => void) {
  const live = useRef({ onChanged, onAdded });
  live.current = { onChanged, onAdded };
  useEffect(() => {
    if (!ownWindows) return;
    const ch = settingsChannel();
    ch.onmessage = (e: MessageEvent<SettingsNote>) => {
      if (e.data.type === "changed") live.current.onChanged();
      else if (e.data.type === "added") live.current.onAdded(e.data.id);
    };
    return () => ch.close();
  }, []);
}
