// window.brevduvaDesktop for the Tauri window: what src/preload.ts gives the page under Electron (see
// ui/src/embed.ts for the page's side). Injected before the page's own scripts; __NATIVE__ is filled in by
// the Rust side with how the window was made. Only the app's own page (on the loopback proxy) gets it.
(() => {
  if (location.protocol !== "http:" || location.hostname !== "127.0.0.1") return;
  const invoke = (cmd, args) => window.__TAURI_INTERNALS__.invoke(cmd, args || {});
  const listen = (event, fn) => { window.__TAURI__.event.listen(event, (e) => fn(e.payload)); };
  // The app's own pages (the composer, Settings: popout.ts) open as windows the app makes (open_app_window), each with
  // its own channel to the app; the page gets a handle that can close it and knows when it has closed. Other addresses
  // go to the webview as before (the app sends them to the browser).
  const handles = new Map();
  listen("brevduva:window-closed", (p) => { const h = handles.get(p && p.name); if (h) { h.closed = true; handles.delete(p.name); } });
  const browserOpen = window.open.bind(window);
  window.open = (url, target, features) => {
    let u;
    try { u = new URL(url, location.href); } catch { return browserOpen(url, target, features); }
    if (u.origin !== location.origin) return browserOpen(url, target, features);
    const name = target && target !== "_blank" ? String(target) : `window-${Math.random().toString(36).slice(2)}`;
    const size = (k) => { const m = new RegExp(`(?:^|,)\\s*${k}\\s*=\\s*(\\d+)`).exec(features || ""); return m ? Number(m[1]) : null; };
    const handle = handles.get(name) || {
      closed: false,
      close() { if (!this.closed) invoke("close_app_window", { name }); },
      focus() { invoke("open_app_window", { url: u.href, name, width: null, height: null }); },
    };
    handles.set(name, handle);
    invoke("open_app_window", { url: u.href, name, width: size("width"), height: size("height") })
      .catch(() => { handle.closed = true; handles.delete(name); });
    return handle;
  };
  // in those windows, the page closes its own window through the app (WebKit closes only windows a script opened)
  // (the app ignores it from the main window, as WebKit does)
  window.close = () => { invoke("close_window"); };
  // Alt pressed and let go on its own shows or hides the menu bar of the app's own windows on Windows and Linux, as
  // Electron's autoHideMenuBar (the app ignores it elsewhere)
  let altAlone = false;
  addEventListener("keydown", (e) => { altAlone = e.key === "Alt" && !e.repeat ? true : (e.key === "Alt" && altAlone); }, true);
  addEventListener("mousedown", () => { altAlone = false; }, true);
  addEventListener("keyup", (e) => { if (e.key === "Alt" && altAlone) invoke("toggle_menu"); altAlone = false; }, true);
  Object.defineProperty(window, "brevduvaDesktop", {
    configurable: false,
    writable: false,
    value: Object.freeze({
      onNavigate: (fn) => listen("brevduva:navigate", fn),
      ready: () => { invoke("bridge_ready"); },
      openTalk: (url) => invoke("open_talk", { url }),
      talkApps: () => invoke("talk_apps"),
      setTalkApp: (app) => invoke("set_talk_app", { app }),
      native: __NATIVE__,
      setNativeLook: (on) => { invoke("set_native_look", { on: !!on }); },
      onAccent: (fn) => listen("brevduva:accent", fn),
      setMenuBar: (state) => { invoke("set_menubar", { state }); },
      onMenuBarAction: (fn) => listen("brevduva:menubar-action", fn),
      focusWindow: () => { invoke("focus_window"); },
      // a message's print page printed by the app (macOS, where the webview ignores print()); rejects where the page
      // prints itself
      printDocument: (html, title) => invoke("print_document", { html, title }),
    }),
  });
})();
