// The app started on its data folder: the page drew its header (with mail, or the first start's Add account), which says
// the service came up on the folder's database with its key. For corpus-update.sh and smoke.mjs; when the script
// is run with window.__smokeQuit set (smoke.mjs does), the app then quits as from its menu.
(async () => {
  if (window.__benchStarted || location.search) return;
  window.__benchStarted = true;
  const inv = (c, a) => window.__TAURI_INTERNALS__.invoke(c, a || {});
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  for (let t = 0; t < 120_000 && !document.querySelector(".header"); t += 200) await sleep(200);
  const me = await fetch("/api/accounts").then((r) => (r.ok ? r.json() : null)).catch(() => null);
  await inv("spike_log", { msg: document.querySelector(".header") ? `started: ${me ? me.length : "?"} accounts` : "not started: no header after 2 minutes" });
  await sleep(4000); // the second start's cleanup runs once the service is up
  await inv("spike_log", { msg: "done" });
  if (window.__smokeQuit) await inv("spike_menu", { id: "tray-quit" });
})();
