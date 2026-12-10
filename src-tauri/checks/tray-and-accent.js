// Run with a development build: BREVDUVA_SPIKE_SCRIPT=checks/tray-and-accent.js cargo run
// 1. The system accent colour the page got (window.brevduvaDesktop.native.accent, and --system-accent on the page).
// 2. The menu bar icon: the page sends its state (as NCMail 0.11.2+ does with setMenuBar), the icon's title and menu
//    follow (capture the menu bar to see it), and picking the meeting's line sends the page an brevduva:menubar-action.
(async () => {
  const log = (msg) => window.__TAURI_INTERNALS__.invoke("spike_log", { msg: String(msg) });
  if (window.__spikeRan) return; window.__spikeRan = true;
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  await sleep(1000);

  const native = window.brevduvaDesktop?.native;
  log(`accent: native.accent=${native?.accent} --system-accent=${getComputedStyle(document.documentElement).getPropertyValue("--system-accent").trim() || "(unset)"}`);

  await window.__TAURI__.event.listen("brevduva:menubar-action", (e) => log(`tray: the page got brevduva:menubar-action ${JSON.stringify(e.payload)}`));
  const inMin = (m) => new Date(Date.now() + m * 60_000).toISOString();
  window.brevduvaDesktop.setMenuBar({
    mail: [{ accountId: "a1", name: "Work", unread: 3 }, { accountId: "a2", name: "Personal", unread: 1 }],
    events: [
      { id: "e1", title: "Weekly standup", start: inMin(12), end: inMin(42), where: "Microsoft Teams meeting", joinable: true },
      { id: "e2", title: "Design review", start: inMin(90), end: inMin(150), joinable: false },
    ],
  });
  log("tray: sent the menu bar state");
  await sleep(1500);
  // the menu's lines are numbered in order of the actions: 0 = the meeting, 1 = Join Meeting, 2 = Design review…
  await window.__TAURI_INTERNALS__.invoke("spike_menu", { id: "mb:1" });
  await sleep(500);
  log("tray: done");
})();
