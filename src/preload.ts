import { contextBridge, ipcRenderer } from "electron";
import type { Notice } from "./notice.ts";
import { HEADER_SLOT, showNotice, type NoticeAction } from "./noticeview.ts";

/**
 * The one thing the page gets from the desktop app: requests to open something (a mailto: link, a message from a notification,
 * "New Message" in the menu), and a way to say it is ready for them. See ui/src/embed.ts.
 */
contextBridge.exposeInMainWorld("brevduvaDesktop", {
  onNavigate: (fn: (open: unknown) => void) => { ipcRenderer.on("brevduva:navigate", (_e, open) => fn(open)); },
  ready: () => ipcRenderer.send("brevduva:ready"),
  /** Open a Nextcloud Talk conversation link in Hubbub, Nextcloud Talk or the browser (asks when both apps are installed). */
  openTalk: (url: string) => ipcRenderer.invoke("brevduva:open-talk", url),
  talkApps: () => ipcRenderer.invoke("brevduva:talk-apps"),
  setTalkApp: (app: string | null) => ipcRenderer.invoke("brevduva:set-talk-app", app),
  /** How this window was made (asked once, at load): native chrome, the system accent colour, the platform, and the app's
   *  name and icon (a data: URL) for the page's header. */
  native: ipcRenderer.sendSync("brevduva:native-info"),
  /** The theme native to this system (macOS on a Mac, GNOME on Linux) was turned on or off: a Mac window changes its sidebar
   *  at once, a Linux window is made again with or without the header bar. */
  setNativeLook: (on: boolean) => ipcRenderer.send("brevduva:set-native-look", on),
  onAccent: (fn: (accent: string | null) => void) => { ipcRenderer.on("brevduva:accent", (_e, c) => fn(c)); },
  /** What the menu bar (or tray) icon shows: each Inbox's unread count and the meetings from now to the end of tomorrow. */
  setMenuBar: (state: unknown) => ipcRenderer.send("brevduva:menubar", state),
  /** Something was picked in the icon's menu: open an event, join its meeting, open an Inbox, New Message, New Event. */
  onMenuBarAction: (fn: (action: unknown) => void) => { ipcRenderer.on("brevduva:menubar-action", (_e, a) => fn(a)); },
});

// ---- the update notice, drawn by Brevduva itself over the page (noticeview.ts): nothing of it is given to the page ----
// Only on the app's own page (not the start-up screen): the main process answers only that page.
if (location.protocol === "http:") {
  let shown: Notice | null = null;
  const act = (action: NoticeAction) => { if (shown) ipcRenderer.send("brevduva:notice-action", { action, kind: shown.kind, version: shown.version }); };
  const draw = (n: Notice | null) => { shown = n; showNotice(document, n, act); };
  ipcRenderer.on("brevduva:notice", (_e, n: Notice | null) => { if (document.body) draw(n); else addEventListener("DOMContentLoaded", () => draw(n), { once: true }); });
  addEventListener("DOMContentLoaded", () => {
    ipcRenderer.invoke("brevduva:notice").then((n: Notice | null) => draw(n)).catch(() => {});
    // the page draws its header (with Brevduva's place in it) after loading, and may draw it again: the notice follows it there
    let queued = false;
    new MutationObserver(() => {
      if (queued || !shown) return;
      const host = document.getElementById("brevduva-update-notice");
      if (host?.parentElement?.matches(HEADER_SLOT)) return; // where it belongs (the common case: checked first, it is cheap)
      if (host?.isConnected && !document.querySelector(HEADER_SLOT)) return;
      queued = true;
      requestAnimationFrame(() => { queued = false; if (shown) draw(shown); });
    }).observe(document.body, { childList: true, subtree: true });
  }, { once: true });
}
