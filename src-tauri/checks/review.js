// Pictures for a visual review: every theme (the system-following ones light and dark) in each window and the main
// screens: Mail with a message open, a message's right-click menu, the calendar week, a new event, contacts, the
// composer window and the Settings window. macOS, a bench build, on a seeded data folder:
//   BREVDUVA_SPIKE_DATA=<copy> BREVDUVA_SPIKE_SHOTS=<dir> BREVDUVA_SPIKE_SCRIPT=src-tauri/checks/review.js target/release/brevduva
// Pictures: <dir>/<theme>-<scheme>-<view>.tiff (WebKit's snapshot of the page, without the window's frame).
(async () => {
  if (window.__benchStarted) return;
  window.__benchStarted = true;
  const inv = (c, a) => window.__TAURI_INTERNALS__.invoke(c, a || {});
  const say = (m) => inv("spike_log", { msg: m });
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const until = async (f, ms = 30_000) => { for (let t = 0; t < ms && !f(); t += 100) await sleep(100); return f(); };
  const button = (t, root = document) => [...root.querySelectorAll("button")].find((b) => b.textContent.trim().includes(t) || b.getAttribute("aria-label") === t);
  const shoot = async (name) => { await sleep(1200); await inv("spike_snapshot", { name }); await sleep(600); };

  const LOOKS = [["macos", "light"], ["macos", "dark"], ["gnome", "light"], ["gnome", "dark"], ["kde", "light"], ["kde", "dark"],
    ["light", "light"], ["dark", "dark"], ["denim", "light"], ["sapphire", "light"], ["quartz", "light"], ["indigo", "light"], ["onyx", "dark"]];
  const VIEWS = ["mail", "menu", "calendar", "event", "contacts", "compose", "settings"];

  // a window the main window opened (composer, Settings): its picture, then it closes
  if (location.search) {
    const name = localStorage.getItem("rv.shot");
    await inv("spike_theme", { scheme: name.split("-")[1] });
    if (location.search.startsWith("?settings")) {
      await until(() => document.querySelector(".settings-nav"));
      (await until(() => button("Appearance and keyboard", document.querySelector(".settings-nav"))))?.click();
    } else await until(() => document.querySelector(".ProseMirror"));
    await shoot(name);
    localStorage.setItem("rv.done", name);
    window.close();
    return;
  }

  const at = Number(localStorage.getItem("rv.at") ?? 0);
  if (at >= LOOKS.length * VIEWS.length) { localStorage.removeItem("rv.at"); say("done"); return; }
  const [theme, scheme] = LOOKS[Math.floor(at / VIEWS.length)];
  const view = VIEWS[at % VIEWS.length];
  const name = `${theme}-${scheme}-${view}`;
  const mode = view === "calendar" || view === "event" ? "calendar" : view === "contacts" ? "contacts" : "mail";
  const want = { "ncmail.pref.theme": theme, "ncmail.mode": mode, "ncmail.cal.view": "week" };
  if (Object.entries(want).some(([k, v]) => localStorage.getItem(k) !== v)) {
    for (const [k, v] of Object.entries(want)) localStorage.setItem(k, v);
    location.reload();
    return;
  }
  await inv("spike_theme", { scheme });
  try {
    await until(() => document.querySelector(".header"), 90_000);
    if (mode === "mail") {
      await until(() => document.querySelector(".list-scroll .msg-row"), 90_000);
      [...document.querySelectorAll(".list-scroll button.msg")].find((b) => b.textContent.includes("400 stories"))?.click();
      await until(() => document.querySelector("iframe.reader-frame")?.contentDocument?.body?.textContent.includes("Story 1"));
    } else await sleep(2500);
    if (view === "menu") {
      const row = document.querySelectorAll(".list-scroll .msg-row")[2];
      const r = row.getBoundingClientRect();
      row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: r.left + 120, clientY: r.top + r.height / 2 }));
      await sleep(400);
    }
    if (view === "event") { document.dispatchEvent(new KeyboardEvent("keydown", { key: "c", bubbles: true })); await until(() => document.querySelector(".cal-editor")); }
    if (view === "compose" || view === "settings") {
      localStorage.removeItem("rv.done");
      localStorage.setItem("rv.shot", name);
      button(view === "compose" ? "New message" : "Account & settings").click();
      if (!(await until(() => localStorage.getItem("rv.done") === name, 30_000))) say(`no picture of ${name}`);
    } else await shoot(name);
  } catch (e) { say(`${name}: ${e?.message ?? e}`); }
  localStorage.setItem("rv.at", String(at + 1));
  location.reload();
})();
