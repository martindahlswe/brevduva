// macOS: the header's text level with the window's traffic-light buttons, in every theme, in the main window (the app's
// name) and the composer window (its title). spike_buttons says where macOS drew the close button; the page says where
// its text is. A bench build, on a seeded data folder:
//   BREVDUVA_SPIKE_DATA=<copy> BREVDUVA_SPIKE_SCRIPT=src-tauri/checks/traffic-lights.js target/release/brevduva
(async () => {
  if (window.__benchStarted) return;
  window.__benchStarted = true;
  const inv = (c, a) => window.__TAURI_INTERNALS__.invoke(c, a || {});
  const say = (m) => inv("spike_log", { msg: m });
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const until = async (f, ms = 30_000) => { for (let t = 0; t < ms && !f(); t += 100) await sleep(100); return f(); };
  const mid = (el) => { const r = el.getBoundingClientRect(); return r.top + r.height / 2; };
  const report = async (where, el) => {
    const b = await inv("spike_buttons");
    if (!el || !b) { say(`${where}: nothing to measure (${el ? "no buttons" : "no text"})`); return; }
    const d = mid(el) - b[1];
    say(`${where}: buttons' centre ${b[1].toFixed(1)}, text's centre ${mid(el).toFixed(1)}: ${Math.abs(d) < 1 ? "level" : `${d > 0 ? "text lower" : "text higher"} by ${Math.abs(d).toFixed(1)} pt`}`);
  };
  const THEMES = ["macos", "light", "dark", "gnome", "kde", "denim", "onyx"];

  if (location.search) {
    // the composer window
    const theme = localStorage.getItem("tl.compose");
    const title = await until(() => document.querySelector(".compose-solo .modal-head b"));
    await sleep(800);
    await report(`${theme} composer`, title);
    localStorage.setItem("tl.composed", theme);
    window.close();
    return;
  }
  const at = Number(localStorage.getItem("tl.at") ?? 0);
  if (at >= THEMES.length) { localStorage.removeItem("tl.at"); say("done"); return; }
  const theme = THEMES[at];
  localStorage.setItem("ncmail.mode", "mail");
  if (localStorage.getItem("ncmail.pref.theme") !== theme) { localStorage.setItem("ncmail.pref.theme", theme); location.reload(); return; }
  await until(() => document.querySelector(".list-scroll .msg-row"), 90_000);
  await sleep(1200);
  await report(`${theme} main window`, document.querySelector(".header .brand span"));
  localStorage.removeItem("tl.composed");
  localStorage.setItem("tl.compose", theme);
  [...document.querySelectorAll("button")].find((b) => b.textContent.includes("New message"))?.click();
  await until(() => localStorage.getItem("tl.composed") === theme, 20_000);
  localStorage.setItem("tl.at", String(at + 1));
  location.reload();
})();
