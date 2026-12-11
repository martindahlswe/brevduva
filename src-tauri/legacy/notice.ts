// The update notice for the Tauri window: what src/preload.ts does under Electron, with the same drawing
// (src/noticeview.ts) and the app's commands instead of IPC (updater.rs). legacy/build.mjs bundles it into
// src/notice.js, which main.rs gives the window as an initialization script. Only the app's own page asks; the app
// answers only the main window.
import type { Notice } from "../../src/notice.ts";
import { HEADER_SLOT, showNotice, type NoticeAction } from "../../src/noticeview.ts";

declare const window: Window & { __TAURI_INTERNALS__: { invoke: (cmd: string, args?: object) => Promise<any> }; __TAURI__: { event: { listen: (e: string, fn: (ev: { payload: any }) => void) => void } } };

// the app's own page: on its scheme (bridge.js), or with BREVDUVA_BACKEND=node on the loopback proxy
const own = location.protocol === "brevduva-app:" || location.host === "brevduva-app.localhost" || (location.protocol === "http:" && location.hostname === "127.0.0.1");
if (own) {
  const invoke = (cmd: string, args?: object) => window.__TAURI_INTERNALS__.invoke(cmd, args ?? {});
  let shown: Notice | null = null;
  const act = (action: NoticeAction) => { if (shown) void invoke("update_notice_action", { action, kind: shown.kind, version: shown.version }); };
  const draw = (n: Notice | null) => { shown = n; showNotice(document, n, act); };
  addEventListener("DOMContentLoaded", () => {
    window.__TAURI__.event.listen("brevduva:notice", (e) => draw(e.payload as Notice | null));
    invoke("update_notice").then((n: Notice | null) => draw(n)).catch(() => {});
    // the page draws its header (with Brevduva's place in it) after loading, and may draw it again: the notice follows it there
    let queued = false;
    new MutationObserver(() => {
      if (queued || !shown) return;
      const host = document.getElementById("brevduva-update-notice");
      if (host?.parentElement?.matches(HEADER_SLOT)) return;
      if (host?.isConnected && !document.querySelector(HEADER_SLOT)) return;
      queued = true;
      requestAnimationFrame(() => { queued = false; if (shown) draw(shown); });
    }).observe(document.body, { childList: true, subtree: true });
  }, { once: true });
}
