// The composer and Settings open as windows of their own, not inside the main window (popout.ts ownWindows), from a
// click and from the shell's menu (no click: WebKit lets a page open a window then only with
// JavaScriptCanOpenWindowsAutomatically, see let_page_open_windows in main.rs). Tauri only. From the repository:
//   macOS:  BREVDUVA_SPIKE_DATA=<copy of a seeded folder> BREVDUVA_SPIKE_SCRIPT=src-tauri/checks/own-windows.js target/release/brevduva
//   Linux:  src-tauri/linux/run.sh run own-windows.js
(async () => {
  if (window.__benchStarted || location.search) return; // (the windows it opens get this script too)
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
    window.__TAURI__.event.emit("ncmail:navigate", { compose: "own-windows@example.org", subject: "From the menu" });
    await sleep(2500);
    expect("a composer asked for by the shell (no click) opens in a window too", !document.querySelector(".compose-win"));
    window.__TAURI__.event.emit("ncmail:navigate", { settings: true });
    await sleep(2500);
    expect("Settings asked for again by the shell stays out of the main window", !document.querySelector(".settings-modal"));
  } catch (e) { ok = false; say(`FAIL: ${e?.message ?? e}`); }
  say(ok ? "done: all passed" : "done: some failed");
})();
