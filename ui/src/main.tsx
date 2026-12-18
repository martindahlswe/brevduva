import { createRoot } from "react-dom/client";
import { App } from "./App.tsx";
import "./styles.css";
import { loadNextcloudTheme } from "./theme.ts";
import { installTheme } from "./themes.ts";
import { primeLastView } from "./cache.ts";
import { DialogProvider, ToastProvider } from "./ui.tsx";
import { TalkAppAsk } from "./TalkAppAsk.tsx";
import { ContextMenuProvider } from "./ContextMenu.tsx";
import { installModalFocus } from "./modalFocus.ts";
import { onLangChange } from "./i18n.ts";
import { desktop } from "./embed.ts";
import type { ReactNode } from "react";
import { ErrorBoundary } from "./CrashReport.tsx";

performance.mark("brevduva:start");

/** Renders the window, and again whenever the language changes (Settings, here or in another window), so every text follows. */
function show(tree: () => ReactNode) {
  const root = createRoot(document.getElementById("root")!);
  onLangChange((l) => {
    document.documentElement.lang = l;
    desktop?.setLanguage?.(l); // the desktop app's own menus, tray and notifications
    root.render(tree());
  });
}
installModalFocus();
// ⌘R / Ctrl+R is Reply in Mail and Refresh in Calendar, Contacts and Tasks (their own handlers), never the web view's
// reload, which would throw away what isn't saved yet; nor are Ctrl+Shift+R and F5 (WebView2 on Windows reloads on them)
window.addEventListener("keydown", (e) => {
  if (e.key === "F5" || ((e.metaKey || e.ctrlKey) && !e.altKey && e.key.toLowerCase() === "r")) e.preventDefault();
});

// "Open in a new window" (popout.ts): this page is the composer only, Settings only, or one message only
const params = new URLSearchParams(location.search);
const composeToken = params.get("compose");
const messageId = params.get("message");
const settingsPage = (() => { try { return JSON.parse(params.get("settings") ?? "null"); } catch { return null; } })();
if (settingsPage) {
  installTheme();
  loadNextcloudTheme();
  const { SettingsWindow } = await import("./SettingsWindow.tsx");
  show(() => <ToastProvider><DialogProvider><ContextMenuProvider><ErrorBoundary><SettingsWindow initial={settingsPage} /></ErrorBoundary></ContextMenuProvider></DialogProvider></ToastProvider>);
} else if (messageId) {
  installTheme();
  loadNextcloudTheme();
  const { MessageWindow } = await import("./MessageWindow.tsx");
  show(() => <ToastProvider><DialogProvider><ContextMenuProvider><ErrorBoundary><MessageWindow id={messageId} /><TalkAppAsk /></ErrorBoundary></ContextMenuProvider></DialogProvider></ToastProvider>);
} else if (composeToken) {
  installTheme();
  loadNextcloudTheme();
  const { ComposeWindow } = await import("./ComposeWindow.tsx");
  show(() => <ToastProvider><DialogProvider><ContextMenuProvider><ErrorBoundary><ComposeWindow token={composeToken} /></ErrorBoundary></ContextMenuProvider></DialogProvider></ToastProvider>);
} else {
  // Start the requests the first screen needs right away (accounts, folders and the list of the view you left), in parallel
  // with loading the app, instead of discovering them one after another after rendering.
  primeLastView();
  installTheme(); // the theme chosen in Settings, before the first paint
  loadNextcloudTheme(); // applies when it arrives; nothing waits for it

  show(() => <ToastProvider><DialogProvider><ContextMenuProvider><ErrorBoundary><App /><TalkAppAsk /></ErrorBoundary></ContextMenuProvider></DialogProvider></ToastProvider>);
}
