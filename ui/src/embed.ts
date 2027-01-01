type Listener = (m: any) => void;
const listeners = new Set<Listener>();
/**
 * The desktop app asks the page to open things (a mailto: link, a message from a notification, "New Message" in its
 * menu) and gets told when the page is ready: its shell offers that as window.brevduvaDesktop (src/preload.ts under
 * Electron, src-tauri/src/bridge.js under Tauri).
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
/** What the app's menus say about the app itself: its version, the update item (its words in the app's language, and
 *  whether it can be picked now), and what is switched on. */
export type AppState = { version: string; update: string; canUpdate: boolean; auto: boolean; tray: boolean };
type DesktopBridge = {
  onNavigate: (fn: (open: unknown) => void) => void; ready: () => void;
  /** opens a Talk conversation link in Hubbub, Nextcloud Talk or the browser (`pick`: what the person chose when asked); `ask`: both apps are there, so ask and call again */
  openTalk?: (url: string, pick?: { app: "hubbub" | "talk" | "web"; remember: boolean }) => Promise<{ app?: "hubbub" | "talk" | "web" | null; copied?: boolean; ask?: boolean }>;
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
  /** Brings this window to the front (a window of the app's own, asked to show something). */
  focusWindow?: () => void;
  /** the Mac app prints a message's print page in a window of its own (its webview ignores print()); rejects where the page prints itself */
  printDocument?: (html: string, title: string) => Promise<void>;
  /**
   * The system-wide New Message shortcut (/api/desktop/quick-compose): the app registers what is saved now (after a
   * change), or lets go of it while new keys are recorded (pause). `error`: the system refused it; `wayland`: it may not
   * work in this Linux session.
   */
  quickCompose?: (pause?: boolean) => Promise<{ error: string | null; wayland: boolean }>;
  /** The language the page speaks (Settings → Language, Automatic resolved): the app's menus, tray and notifications follow it. */
  setLanguage?: (lang: "en" | "sv") => void;
  /** The app's own choices, for a phone, which has no menus (AppSettings.tsx): how they are, picking one (it does what its menu item does), and how they are after that or when an update comes along. */
  appState?: () => Promise<AppState>;
  appChoice?: (id: "update" | "auto" | "tray" | "default" | "logs" | "data" | "reload" | "github" | "quit") => Promise<void>;
  onAppState?: (fn: (s: AppState) => void) => void;
  /** The view the window shows: the menu's File → New (⌘N / Ctrl+N) follows it (New Message, New Event…). */
  setView?: (view: "mail" | "calendar" | "contacts" | "tasks") => void;
};
export const desktop: DesktopBridge | undefined = (window as any).brevduvaDesktop;
desktop?.onNavigate((open) => listeners.forEach((l) => l({ type: "brevduva:navigate", open })));
/** What the desktop app asked the page to do ("brevduva:navigate"). */
export const onDesktop = (type: string, fn: (m: any) => void) => { const l: Listener = (m) => { if (m.type === type) fn(m); }; listeners.add(l); return () => { listeners.delete(l); }; };

export const tellDesktopReady = () => { desktop?.ready(); };
