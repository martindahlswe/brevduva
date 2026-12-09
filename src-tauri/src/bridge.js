// window.ncmailDesktop for the Tauri window: what src/preload.ts gives the page under Electron (see
// ui/src/embed.ts for the page's side). Injected before the page's own scripts; __NATIVE__ is filled in by
// the Rust side with how the window was made. Only the app's own page (on the loopback proxy) gets it.
(() => {
  if (location.protocol !== "http:" || location.hostname !== "127.0.0.1") return;
  const invoke = (cmd, args) => window.__TAURI_INTERNALS__.invoke(cmd, args || {});
  const listen = (event, fn) => { window.__TAURI__.event.listen(event, (e) => fn(e.payload)); };
  Object.defineProperty(window, "ncmailDesktop", {
    configurable: false,
    writable: false,
    value: Object.freeze({
      onNavigate: (fn) => listen("ncmail:navigate", fn),
      ready: () => { invoke("bridge_ready"); },
      openTalk: (url) => invoke("open_talk", { url }),
      talkApps: () => invoke("talk_apps"),
      setTalkApp: (app) => invoke("set_talk_app", { app }),
      native: __NATIVE__,
      setNativeLook: (on) => { invoke("set_native_look", { on: !!on }); },
      onAccent: (fn) => listen("ncmail:accent", fn),
      setMenuBar: (state) => { invoke("set_menubar", { state }); },
      onMenuBarAction: (fn) => listen("ncmail:menubar-action", fn),
      focusWindow: () => { invoke("focus_window"); },
    }),
  });
})();
