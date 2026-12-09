import { useEffect, useRef } from "react";
import { api } from "./api.ts";
import { inFrame } from "./embed.ts";
import type { ComposeInit, SentInfo } from "./Compose.tsx";
import type { useToast } from "./ui.tsx";

/**
 * The composer in a window of its own ("Open in a new window"). The app saves the draft, puts what is being written in
 * localStorage under a one-time token and opens `<the app's page>?compose=<token>`, which shows only the composer
 * (ComposeWindow.tsx). That window tells the app when it sent something or changed a draft, over a BroadcastChannel; the
 * app then shows "Sending…" with Undo, as for the composer inside it, and reloads its lists.
 *
 * Not inside Nextcloud's page: there the app has a session only in its frame, and a window of its own would have none.
 */
export const canPopOut = !inFrame && typeof BroadcastChannel !== "undefined";
const KEY = "ncmail.popout.";
const CHANNEL = "ncmail.compose";
/** The window's name: one window per message, and a second press does not open another (the composer closes). */
const name = (token: string) => `ncmail-compose-${token}`;

export type Note = { type: "sent"; id: string; info: SentInfo } | { type: "ack"; id: string } | { type: "changed" } | { type: "handoff"; token: string };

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

/** In the app: listens to the composer windows. */
export function useComposeWindows(onSent: (s: SentInfo) => void, onChanged: () => void) {
  const live = useRef({ onSent, onChanged });
  live.current = { onSent, onChanged };
  useEffect(() => {
    if (!canPopOut) return;
    const ch = channel();
    ch.onmessage = (e: MessageEvent<Note>) => {
      const m = e.data;
      if (m.type === "sent") { ch.postMessage({ type: "ack", id: m.id } satisfies Note); live.current.onSent(m.info); live.current.onChanged(); }
      else if (m.type === "changed") live.current.onChanged();
    };
    return () => ch.close();
  }, []);
}

/** "Sending…" with Undo (or "Message sent"), the same in the app and in a composer window. Undo opens the message again. */
export function sentToast(toast: ReturnType<typeof useToast>, s: SentInfo, reopen: (init: ComposeInit) => void) {
  if (!s.outboxId) { toast({ message: "Message sent", kind: "success", ttl: 3500 }); return 3500; }
  const ttl = s.scheduledFor ? 8000 : Math.max(3, s.delay) * 1000;
  toast({
    message: s.scheduledFor ? `Scheduled for ${s.scheduledFor}` : "Sending…", kind: "success", ttl,
    action: { label: "Undo", run: async () => {
      try { await api(`/outbox/${s.outboxId}/cancel`, { method: "POST" }); reopen(s.snapshot); toast({ message: "Sending cancelled. Your message is open again.", ttl: 4000 }); }
      catch { toast({ message: "Too late: the message was already sent.", kind: "error" }); }
    } },
  });
  return ttl;
}
