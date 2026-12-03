import { contextBridge, ipcRenderer } from "electron";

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
