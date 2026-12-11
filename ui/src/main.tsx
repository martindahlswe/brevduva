import { createRoot } from "react-dom/client";
import { App } from "./App.tsx";
import "./styles.css";
import { loadNextcloudTheme } from "./theme.ts";
import { installTheme } from "./themes.ts";
import { primeLastView } from "./cache.ts";
import { DialogProvider, ToastProvider } from "./ui.tsx";
import { ContextMenuProvider } from "./ContextMenu.tsx";
import { installModalFocus } from "./modalFocus.ts";

performance.mark("brevduva:start");
installModalFocus();

// "Open in a new window" (popout.ts): this page is the composer only, or Settings only
const params = new URLSearchParams(location.search);
const composeToken = params.get("compose");
const settingsPage = (() => { try { return JSON.parse(params.get("settings") ?? "null"); } catch { return null; } })();
if (settingsPage) {
  installTheme();
  loadNextcloudTheme();
  const { SettingsWindow } = await import("./SettingsWindow.tsx");
  createRoot(document.getElementById("root")!).render(<ToastProvider><DialogProvider><ContextMenuProvider><SettingsWindow initial={settingsPage} /></ContextMenuProvider></DialogProvider></ToastProvider>);
} else if (composeToken) {
  installTheme();
  loadNextcloudTheme();
  const { ComposeWindow } = await import("./ComposeWindow.tsx");
  createRoot(document.getElementById("root")!).render(<ToastProvider><DialogProvider><ContextMenuProvider><ComposeWindow token={composeToken} /></ContextMenuProvider></DialogProvider></ToastProvider>);
} else {
  // Start the requests the first screen needs right away (accounts, folders and the list of the view you left), in parallel
  // with loading the app, instead of discovering them one after another after rendering.
  primeLastView();
  installTheme(); // the theme chosen in Settings, before the first paint
  loadNextcloudTheme(); // applies when it arrives; nothing waits for it

  createRoot(document.getElementById("root")!).render(<ToastProvider><DialogProvider><ContextMenuProvider><App /></ContextMenuProvider></DialogProvider></ToastProvider>);
}
