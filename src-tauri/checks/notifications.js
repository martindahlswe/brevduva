// Run with the spike's app bundle (notifications need one), from src-tauri/:
//   BREVDUVA_SPIKE_SCRIPT=checks/notifications.js "../target/debug/bundle/macos/Brevduva Spike.app/Contents/MacOS/brevduva"
// Shows a notification as one for new mail would be and lists what is in Notification Centre. Clicking it should log
// "notification clicked: spike-test-1" and send the page { message: "spike-test-1" } (onNavigate, logged here).
(async () => {
  const invoke = window.__TAURI_INTERNALS__.invoke;
  const log = (msg) => invoke("spike_log", { msg: String(msg) });
  if (window.__spikeRan) return; window.__spikeRan = true;
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  await window.__TAURI__.event.listen("brevduva:navigate", (e) => log(`notify: the page was asked to open ${JSON.stringify(e.payload)}`));
  await sleep(3000); // time to answer macOS's permission prompt the first time
  await invoke("spike_notify", { id: "spike-test-1", title: "Anna Svensson", subtitle: "Work", body: "Lunch on Friday?" });
  log("notify: shown");
  await sleep(1500);
  await invoke("spike_delivered");
  log("notify: done");
})();
