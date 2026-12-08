/**
 * Mail runs inside Nextcloud's page. Nextcloud (the parent window) vouches for the user: it hands this frame a short-lived signed token,
 * which the server exchanges for a session. The session is short and is renewed the same way, so it ends when the Nextcloud session does.
 * Messages are only accepted from the parent window, from the Nextcloud address the server was configured with.
 */
export const inFrame = window.parent !== window;
let parentOrigin = "";
export const setParentOrigin = (o: string) => { parentOrigin = o; };

type Listener = (m: any) => void;
const listeners = new Set<Listener>();
window.addEventListener("message", (e) => {
  if (!parentOrigin || e.origin !== parentOrigin || e.source !== window.parent || !e.data || typeof e.data.type !== "string" || !e.data.type.startsWith("ncmail:")) return;
  listeners.forEach((l) => l(e.data));
});
const post = (type: string, extra: object = {}) => { if (inFrame && parentOrigin) window.parent.postMessage({ type, ...extra }, parentOrigin); };
const once = (type: string[], ms: number) => new Promise<any>((resolve) => {
  const l: Listener = (m) => { if (type.includes(m.type)) { clearTimeout(t); listeners.delete(l); resolve(m); } };
  const t = setTimeout(() => { listeners.delete(l); resolve(null); }, ms);
  listeners.add(l);
});
/**
 * In a desktop app there is no Nextcloud around the page: the app itself asks to open things (a mailto: link,
 * a message from a notification, "New Message" in its menu). Its preload script offers that as window.ncmailDesktop.
 */
/**
 * What a desktop app's menu-bar (tray) icon shows (built in menuBarState.ts): each account's Inbox unread count, and the timed
 * events from now (ones going on included) to the end of tomorrow, soonest first, at most 20. Times are ISO with an offset.
 * `where` is the meeting's service when it has a link ("Microsoft Teams meeting", "Google Meet", "Nextcloud Talk"), otherwise
 * the location on one line.
 */
export type MenuBarState = {
  mail: { accountId: string; name: string; unread: number }[];
  events: { id: string; title: string; start: string; end: string; where?: string; joinable: boolean }[];
};
/** What was picked in that menu (the desktop app shows the window first). */
export type MenuBarAction =
  | { kind: "event"; id: string } // the event, in Calendar
  | { kind: "join"; id: string } // its meeting, as Join meeting does
  | { kind: "inbox"; accountId: string } // that account's Inbox, in Mail
  | { kind: "compose" } // New message
  | { kind: "new-event" }; // New event, in Calendar
type DesktopBridge = {
  onNavigate: (fn: (open: unknown) => void) => void; ready: () => void;
  openTalk?: (url: string) => Promise<{ app: "hubbub" | "talk" | "web" | null; copied?: boolean }>;
  talkApps?: () => Promise<{ hubbub: boolean; talk: string | null; choice: "hubbub" | "talk" | "web" | null } | null>;
  setTalkApp?: (app: "hubbub" | "talk" | "web" | null) => Promise<void>;
  /** The window as it was opened: native chrome (the macOS theme on a Mac, the GNOME theme on Linux), the system accent colour, the platform. */
  native?: { chrome: boolean; accent: string | null; platform: string;
    /** the desktop app's own name and icon (a data: URL), shown as the brand in its window's title bar */
    appName?: string; appIcon?: string };
  setNativeLook?: (on: boolean) => void;
  onAccent?: (fn: (accent: string | null) => void) => void;
  /** The menu bar's state: sent when it changes and at least every 5 minutes; null while there is nothing to show yet. Main window only. */
  setMenuBar?: (state: MenuBarState | null) => void;
  /** Called once, with what to do when something in the menu bar is picked. */
  onMenuBarAction?: (fn: (a: MenuBarAction) => void) => void;
};
export const desktop: DesktopBridge | undefined = (window as any).ncmailDesktop;
desktop?.onNavigate((open) => listeners.forEach((l) => l({ type: "ncmail:navigate", open })));
export const onParent = (type: string, fn: (m: any) => void) => { const l: Listener = (m) => { if (m.type === type) fn(m); }; listeners.add(l); return () => { listeners.delete(l); }; };

export interface Me { authRequired?: boolean; desktop?: boolean; user?: string | null; nextcloudOrigin?: string; standalone?: boolean; sessionSeconds?: number }
let me: Promise<Me | null> | null = null;
/** Who the session cookie belongs to (and how to sign in). Started by main.tsx before React loads, so the answer is usually there by the first render. */
export const authCheck = () => me ??= fetch("/api/auth/me").then((r) => r.json()).catch(() => null);

let inflight: Promise<string | null> | null = null;
/**
 * Ask Nextcloud for a token and exchange it for a session. Returns the user Nextcloud vouched for (the session is now theirs),
 * or null when Nextcloud will not vouch for anyone any more.
 */
export function handshake(first = false): Promise<string | null> {
  if (!inFrame || !parentOrigin) return Promise.resolve(null); // nobody to ask (yet)
  return (inflight ??= (async () => {
    try {
      const reply = once(["ncmail:token", "ncmail:no-session"], 10_000);
      // Asked again every second until Nextcloud answers: this frame can be ready before Nextcloud's page has run the script
      // that listens (it is deferred), and a message sent before that is lost. Extra answers are ignored (a token unused expires).
      const ask = () => post(first ? "ncmail:hello" : "ncmail:token-request");
      ask();
      const again = setInterval(ask, 1000);
      const m = await reply.finally(() => clearInterval(again));
      if (m?.type !== "ncmail:token") return null;
      const r = await fetch("/api/auth/handoff", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ token: m.token }) });
      if (!r.ok) return null;
      return String((await r.json().catch(() => ({})))?.user ?? "") || null;
    } catch { return null; } finally { inflight = null; }
  })());
}

/**
 * Keep the session alive while the page is in use: renew every few minutes and whenever the tab comes back. If Nextcloud now
 * vouches for someone else (another person signed in to Nextcloud in this browser), the page starts over for that person.
 */
export function keepSession(seconds: number, user: string, onLost: () => void, onOtherUser: () => void) {
  let last = Date.now();
  const renew = async () => { const u = await handshake(); if (!u) onLost(); else if (u !== user) onOtherUser(); else last = Date.now(); };
  const every = Math.max(60, Math.min(300, Math.floor(seconds / 3))) * 1000;
  const t = setInterval(() => { if (!document.hidden) renew(); }, every);
  const vis = () => { if (!document.hidden && Date.now() - last > every / 2) renew(); };
  document.addEventListener("visibilitychange", vis);
  return () => { clearInterval(t); document.removeEventListener("visibilitychange", vis); };
}

export const tellParentReady = () => { post("ncmail:ready"); desktop?.ready(); };
// One request at a time: each one replaces Nextcloud's app password, so two at once could leave the service with a revoked one.
let linking: Promise<void> | null = null;
export const askParentToLink = (): Promise<void> => linking ??= (async () => {
  try { const done = once(["ncmail:link-done"], 20_000); post("ncmail:need-link"); await done; } finally { linking = null; }
})();
