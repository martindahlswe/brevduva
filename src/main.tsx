import { createRoot } from "react-dom/client";
import { App } from "./App.tsx";
import "./styles.css";
import { loadNextcloudTheme } from "./theme.ts";
import { installTheme } from "./themes.ts";
import { primeLastView } from "./cache.ts";
import { DialogProvider, ToastProvider } from "./ui.tsx";
import { ContextMenuProvider } from "./ContextMenu.tsx";
import { installModalFocus } from "./modalFocus.ts";
import { authCheck } from "./embed.ts";

performance.mark("ncmail:start");
installModalFocus();

// "Open in a new window" (popout.ts): this page is the composer only
const composeToken = new URLSearchParams(location.search).get("compose");
if (composeToken) {
  installTheme();
  loadNextcloudTheme();
  const { ComposeWindow } = await import("./ComposeWindow.tsx");
  createRoot(document.getElementById("root")!).render(<ToastProvider><DialogProvider><ContextMenuProvider><ComposeWindow token={composeToken} /></ContextMenuProvider></DialogProvider></ToastProvider>);
} else {
  // Start the requests the first screen needs right away (who is signed in, accounts, folders and the list of the view you left),
  // in parallel with loading the app, instead of discovering them one after another after rendering.
  authCheck();
  primeLastView();
  installTheme(); // the theme chosen in Settings, before the first paint
  loadNextcloudTheme(); // applies when it arrives; nothing waits for it

  createRoot(document.getElementById("root")!).render(<ToastProvider><DialogProvider><ContextMenuProvider><App /></ContextMenuProvider></DialogProvider></ToastProvider>);
}
