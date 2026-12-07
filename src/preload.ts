import { contextBridge, ipcRenderer } from "electron";
import type { Notice } from "./notice.ts";
import { showNotice, type NoticeAction } from "./noticeview.ts";

/**
 * The one thing the page gets from the desktop app: requests to open something (a mailto: link, a message from a notification,
 * "New Message" in the menu), and a way to say it is ready for them. See apps/web/src/embed.ts.
 */
contextBridge.exposeInMainWorld("ncmailDesktop", {
  onNavigate: (fn: (open: unknown) => void) => { ipcRenderer.on("ncmail:navigate", (_e, open) => fn(open)); },
  ready: () => ipcRenderer.send("ncmail:ready"),
  /** Open a Nextcloud Talk conversation link in Hubbub, Nextcloud Talk or the browser (asks when both apps are installed). */
  openTalk: (url: string) => ipcRenderer.invoke("ncmail:open-talk", url),
  talkApps: () => ipcRenderer.invoke("ncmail:talk-apps"),
  setTalkApp: (app: string | null) => ipcRenderer.invoke("ncmail:set-talk-app", app),
  /** How this window was made (asked once, at load): native chrome, the system accent colour, the platform. */
  native: ipcRenderer.sendSync("ncmail:native-info"),
  /** The theme native to this system (macOS on a Mac, GNOME on Linux) was turned on or off: the window is made again with or without the native title bar. */
  setNativeLook: (on: boolean) => ipcRenderer.send("ncmail:set-native-look", on),
  onAccent: (fn: (accent: string | null) => void) => { ipcRenderer.on("ncmail:accent", (_e, c) => fn(c)); },
});

// ---- the update notice, drawn by Brevduva itself over the page (noticeview.ts): nothing of it is given to the page ----
// Only on the app's own page (not the start-up screen): the main process answers only that page.
if (location.protocol === "http:") {
  let shown: Notice | null = null;
  const act = (action: NoticeAction) => { if (shown) ipcRenderer.send("brevduva:notice-action", { action, kind: shown.kind, version: shown.version }); };
  const draw = (n: Notice | null) => { shown = n; showNotice(document, n, act); };
  ipcRenderer.on("brevduva:notice", (_e, n: Notice | null) => { if (document.body) draw(n); else addEventListener("DOMContentLoaded", () => draw(n), { once: true }); });
  addEventListener("DOMContentLoaded", () => { ipcRenderer.invoke("brevduva:notice").then((n: Notice | null) => draw(n)).catch(() => {}); }, { once: true });
}
