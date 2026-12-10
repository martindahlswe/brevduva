// The composer and Settings open as windows of their own, not inside the main window (popout.ts ownWindows), from a
// click and from the shell's menu (no click: WebKit lets a page open a window then only with
// JavaScriptCanOpenWindowsAutomatically, see let_page_open_windows in main.rs). Tauri only. From the repository:
//   macOS:  BREVDUVA_SPIKE_DATA=<copy of a seeded folder> BREVDUVA_SPIKE_SCRIPT=src-tauri/checks/own-windows.js target/release/brevduva
//   Linux:  src-tauri/linux/run.sh run own-windows.js
(async () => {
  // In the windows it opens (the app gives them this script too): each must be a window of its own to the app, not the
  // main window (a drag in the composer once moved the main window, and its buttons did nothing), and able to close
  // itself. What it finds goes to the main window's half through localStorage.
  if (location.search) {
    if (window.__benchStarted) return;
    window.__benchStarted = true;
    const inv = (c, a) => window.__TAURI_INTERNALS__.invoke(c, a || {});
    const label = window.__TAURI_INTERNALS__.metadata?.currentWindow?.label;
    const resizable = await inv("plugin:window|is_resizable", { label }).catch(() => false);
    const all = await inv("plugin:window|get_all_windows").catch(() => []);
    const kind = location.search.startsWith("?settings") ? "settings" : "compose";
    // the message handed over to it (popout.ts), drawn in its fields
    for (let i = 0; i < 50 && kind === "compose" && !document.querySelector("input"); i++) await new Promise((r) => setTimeout(r, 100));
    const fields = [...document.querySelectorAll("input")].map((i) => i.value).join("|");
    localStorage.setItem(`own-windows:${kind}:${label}`, JSON.stringify({ own: label !== "main" && all.includes(label), resizable, fields }));
    inv("spike_log", { msg: `${kind} window: thinks it is ${label}, resizable ${resizable}` });
    if (kind === "compose") { await new Promise((r) => setTimeout(r, 1500)); window.close(); }
    return;
  }
  if (window.__benchStarted) return;
  window.__benchStarted = true;
  const say = (m) => window.__TAURI_INTERNALS__.invoke("spike_log", { msg: m });
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const button = (text) => [...document.querySelectorAll("button")].find((b) => b.textContent.includes(text));
  let ok = true;
  const expect = (what, cond) => { ok &&= cond; say(`${cond ? "ok" : "FAIL"}: ${what}`); };
  try {
    for (let i = 0; i < 900 && !document.querySelector(".list-scroll .msg-row"); i++) await sleep(100);
    await sleep(1000);
    button("New message").click();
    await sleep(2500);
    expect("New message opens the composer in a window of its own", !document.querySelector(".compose-win"));
    button("Account & settings").click();
    await sleep(2500);
    expect("Account & settings opens Settings in a window of its own", !document.querySelector(".settings-modal"));
    window.__TAURI__.event.emit("brevduva:navigate", { compose: "own-windows@example.org", subject: "From the menu" });
    await sleep(2500);
    expect("a composer asked for by the shell (no click) opens in a window too", !document.querySelector(".compose-win"));
    // the menu's New Message (and Ctrl+N), which asks for a message to no one yet: { compose: "" }
    // (counted below: a third composer; the others close themselves meanwhile, so counting windows here proves nothing)
    await window.__TAURI_INTERNALS__.invoke("spike_menu", { id: "new-message" });
    await sleep(2500);
    expect("the menu's New Message keeps out of the main window", !document.querySelector(".compose-win"));
    window.__TAURI__.event.emit("brevduva:navigate", { settings: true });
    await sleep(2500);
    expect("Settings asked for again by the shell stays out of the main window", !document.querySelector(".settings-modal"));
    await sleep(2000);
    const found = Object.keys(localStorage).filter((k) => k.startsWith("own-windows:")).map((k) => [k, JSON.parse(localStorage.getItem(k))]);
    const composers = found.filter(([k]) => k.startsWith("own-windows:compose:")), settings = found.filter(([k]) => k.startsWith("own-windows:settings:"));
    expect(`each window is its own to the app, not the main window (${found.map(([k]) => k.split(":")[2]).join(", ")})`, found.length >= 3 && found.every(([, v]) => v.own));
    expect("each window can be resized", found.length >= 3 && found.every(([, v]) => v.resizable));
    expect("Settings asked for twice is one window", settings.length === 1);
    expect("the composer from the menu shows the message handed to it", composers.some(([, v]) => v.fields.includes("From the menu")));
    // (dragging by the header can't be done from a script: being its own window to the app, above, is what it needed)
    const open = await window.__TAURI_INTERNALS__.invoke("plugin:window|get_all_windows");
    expect(`the menu's New Message opened a composer too (${composers.length} composers, 3 asked for)`, composers.length === 3);
    expect(`the composers closed themselves with window.close() (open now: ${open.join(", ")})`, open.length === 2);
  } catch (e) { ok = false; say(`FAIL: ${e?.message ?? e}`); }
  say(ok ? "done: all passed" : "done: some failed");
})();
