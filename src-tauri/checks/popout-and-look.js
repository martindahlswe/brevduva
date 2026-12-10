// Run with a development build: BREVDUVA_SPIKE_SCRIPT=checks/popout-and-look.js cargo run
// Switches to the macOS theme (the window gets the translucent sidebar), then opens the composer in a window of its own
// the way popout.ts does, and reports through spike_log whether the window took the message.
(async () => {
  const log = (msg) => window.__TAURI_INTERNALS__.invoke("spike_log", { msg: String(msg) });
  const KEY = "ncmail.pref.theme";
  if (localStorage.getItem(KEY) !== "macos") {
    log("switching to the macOS theme and reloading");
    localStorage.setItem(KEY, "macos");
    location.reload();
    return;
  }
  if (window.__spikeRan) return; window.__spikeRan = true;
  await new Promise((r) => setTimeout(r, 1500));
  log(`theme=${document.documentElement.dataset.ncmailTheme} native-chrome=${document.documentElement.classList.contains("native-chrome")} platform=${document.documentElement.dataset.platform}`);
  // the composer in a window of its own, as popout.ts does it: the window first, then the message by localStorage + BroadcastChannel
  const token = "spiketest";
  const url = new URL(location.href); url.search = `?compose=${token}`; url.hash = "";
  const w = window.open(url.toString(), `ncmail-compose-${token}`, "popup,width=760,height=640");
  log(`window.open returned ${w ? "a window" : "null"}`);
  if (!w) return;
  await new Promise((r) => setTimeout(r, 2500)); // the window is up and waiting for its message (takeHandoff)
  localStorage.setItem(`ncmail.popout.${token}`, JSON.stringify({ to: "someone@example.com", subject: "Written in a window of its own", body: "Handed over through localStorage and a BroadcastChannel." }));
  const ch = new BroadcastChannel("ncmail.compose"); ch.postMessage({ type: "handoff", token }); ch.close();
  await new Promise((r) => setTimeout(r, 2000));
  log(`handoff taken by the compose window: ${localStorage.getItem(`ncmail.popout.${token}`) === null}`);
})();
