// In the updated app (BREVDUVA_SPIKE_SCRIPT, a --bench build): waits for the downloaded update, presses Restart now,
// and in the new version reports its "updated" notice and quits (docs/releasing-tauri.md). The version it expects to
// end on is in NEXT (linux/inside.sh update1 writes a copy with another). The page is on http: up to 0.12 (and on Windows),
// on the app's own scheme from 1.0.
const NEXT = "0.12.1";
(async () => {
  if (window.__p || location.search || !["http:", "brevduva-app:"].includes(location.protocol)) return; window.__p = 1;
  const inv = (c, a) => window.__TAURI_INTERNALS__.invoke(c, a || {});
  const say = (m) => inv("spike_log", { msg: m });
  const version = await inv("plugin:app|version");
  say(`RUNNING ${version}`);
  for (let i = 0; i < 240; i++) {
    const n = await inv("update_notice");
    const drawn = !!document.getElementById("brevduva-update-notice");
    if (n && i % 10 === 0) say(`notice ${n.kind} ${n.version} drawn=${drawn}${n.highlights ? " lines=" + n.highlights.length : ""}`);
    if (n?.kind === "ready") { say(`READY ${n.version}: restarting`); await new Promise(r => setTimeout(r, 1500)); inv("update_notice_action", { action: "restart", kind: "ready", version: n.version }); return; }
    if (version === NEXT && n?.kind === "updated") { say(`UPDATED to ${n.version} drawn=${drawn}`); await new Promise(r => setTimeout(r, 1500)); inv("spike_menu", { id: "tray-quit" }); return; }
    await new Promise(r => setTimeout(r, 500));
  }
  say("TIMEOUT");
})();
