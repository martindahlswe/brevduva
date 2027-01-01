// window.brevduvaDesktop for the Tauri window: what src/preload.ts gives the page under Electron (see
// ui/src/embed.ts for the page's side). Injected before the page's own scripts; __NATIVE__ is filled in by
// the Rust side with how the window was made. Only the app's own page gets it: on the app's own scheme
// (brevduva-app://localhost, on Windows http://brevduva-app.localhost), or with BREVDUVA_BACKEND=node on the loopback proxy.
(() => {
  const scheme = location.protocol === "brevduva-app:" || location.host === "brevduva-app.localhost";
  if (!scheme && (location.protocol !== "http:" || location.hostname !== "127.0.0.1")) return;
  const invoke = (cmd, args) => window.__TAURI_INTERNALS__.invoke(cmd, args || {});
  // On the app's scheme the live updates (/api/events) can't stream as an answer: they come over a Tauri channel
  // (service.rs events), read here as an EventSource, so the page needn't know. Messages carry their order (index);
  // {"lagged":true} means the window fell behind, and the stream reconnects after 3 seconds, as an event stream does.
  if (scheme) {
    const Native = window.EventSource;
    const I = window.__TAURI_INTERNALS__;
    class AppEvents extends EventTarget {
      constructor(url, init) {
        super();
        const u = new URL(url, location.href);
        if (u.origin !== location.origin || u.pathname !== "/api/events") return new Native(url, init);
        this.url = u.href;
        this.withCredentials = false;
        this.readyState = 0;
        this.onopen = this.onmessage = this.onerror = null;
        this.open();
      }
      open() {
        let next = 0;
        const held = new Map();
        this.id = I.transformCallback((p) => {
          held.set(p.index, p);
          while (held.has(next)) {
            const q = held.get(next);
            held.delete(next);
            next++;
            if (q.end) { this.fail(false); return; }
            if (this.readyState === 2) return;
            if (q.message === '{"lagged":true}') { this.fail(false); return; }
            this.fire("message", new MessageEvent("message", { data: q.message, origin: location.origin }));
          }
        });
        invoke("events", { channel: `__CHANNEL__:${this.id}` }).then(
          () => { if (this.readyState !== 2) { this.readyState = 1; this.fire("open"); } },
          () => this.fail(false),
        );
      }
      fail(closed) {
        if (this.readyState === 2) return;
        I.unregisterCallback(this.id);
        this.readyState = closed ? 2 : 0;
        this.fire("error");
        if (!closed) setTimeout(() => { if (this.readyState !== 2) this.open(); }, 3000);
      }
      fire(type, ev = new Event(type)) {
        this.dispatchEvent(ev);
        const h = this[`on${type}`];
        if (typeof h === "function") h.call(this, ev);
      }
      close() {
        if (this.readyState === 2) return;
        this.readyState = 2;
        I.unregisterCallback(this.id);
      }
    }
    Object.assign(AppEvents, { CONNECTING: 0, OPEN: 1, CLOSED: 2 });
    window.EventSource = AppEvents;

    // WKWebView hands a scheme's handler no body for a FormData with a file in it, or a Blob (they're streamed, and
    // only whole bodies get through): such a body is made into bytes here first, with the multipart type and boundary
    // the browser would have sent. Uploads, attachments and key imports go this way.
    const streamed = (b) => b instanceof FormData || b instanceof Blob;
    const asBytes = async (b) => {
      const r = new Response(b);
      return { bytes: await r.arrayBuffer(), type: r.headers.get("content-type") };
    };
    const nativeFetch = window.fetch.bind(window);
    window.fetch = async (input, init) => {
      if (init && streamed(init.body)) {
        const { bytes, type } = await asBytes(init.body);
        const headers = new Headers(init.headers);
        if (type && !(init.body instanceof Blob && headers.has("content-type"))) headers.set("content-type", type);
        return nativeFetch(input, { ...init, body: bytes, headers });
      }
      return nativeFetch(input, init);
    };
    const nativeSend = XMLHttpRequest.prototype.send;
    const nativeHeader = XMLHttpRequest.prototype.setRequestHeader;
    XMLHttpRequest.prototype.setRequestHeader = function (name, value) {
      if (name.toLowerCase() === "content-type") this.__type = true;
      return nativeHeader.call(this, name, value);
    };
    XMLHttpRequest.prototype.send = function (body) {
      if (!streamed(body)) return nativeSend.call(this, body);
      asBytes(body).then(({ bytes, type }) => {
        if (type && !(body instanceof Blob && this.__type)) nativeHeader.call(this, "content-type", type);
        nativeSend.call(this, bytes);
      }, () => nativeSend.call(this, body));
    };
  }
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
      openTalk: (url, pick) => invoke("open_talk", { url, pick: pick?.app ?? null, remember: !!pick?.remember }),
      talkApps: () => invoke("talk_apps"),
      setTalkApp: (app) => invoke("set_talk_app", { choice: app ?? null }),
      native: __NATIVE__,
      setNativeLook: (on) => { invoke("set_native_look", { on: !!on }); },
      onAccent: (fn) => listen("brevduva:accent", fn),
      setMenuBar: (state) => { invoke("set_menubar", { state }); },
      onMenuBarAction: (fn) => listen("brevduva:menubar-action", fn),
      focusWindow: () => { invoke("focus_window"); },
      // a message's print page printed by the app (macOS, where the webview ignores print()); rejects where the page
      // prints itself
      printDocument: (html, title) => invoke("print_document", { html, title }),
      // the system-wide New Message shortcut (quick.rs): registers what Settings saved (or lets go of it while new keys
      // are recorded: pause) and says whether the system took it
      quickCompose: (pause) => invoke("quick_compose", { pause: !!pause }),
      // the page's language (Settings → Language): the app's menus, tray and notifications follow it (lang.rs)
      setLanguage: (lang) => { invoke("set_language", { lang: String(lang) }); },
      // what the menus have and a phone has no menus for (Settings → App and updates): how things are, a choice, and
      // how they are after it or when an update comes along
      appState: () => invoke("app_state"),
      appChoice: (id) => invoke("app_choice", { id: String(id) }),
      onAppState: (fn) => listen("brevduva:app-state", fn),
      // the view the window shows (Mail, Calendar, Contacts, Tasks): File → New follows it (New Message, New Event…)
      setView: (view) => { invoke("set_view", { view: String(view) }); },
    }),
  });
})();
