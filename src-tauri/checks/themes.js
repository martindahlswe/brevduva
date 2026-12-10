// Every theme in turn, for side-by-side pictures of both shells (checks/capture-themes.mjs takes them). For each theme
// it sets the page's setting, reloads, opens the newsletter in the reader, then says "capture <theme>" and waits for
// 3 s for the picture to be taken before going on. Where it is in the list is kept in localStorage across the reloads.
(async () => {
  if (window.__benchStarted) return;
  window.__benchStarted = true;
  const bench = (window.__bench = { lines: [], done: false });
  const say = (m) => { bench.lines.push(m); try { window.__TAURI_INTERNALS__?.invoke("spike_log", { msg: m }); } catch {} };
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const THEMES = ["light", "dark", "macos", "gnome", "kde", "denim", "sapphire", "quartz", "indigo", "onyx"];
  const AT = "bench.themes.at", KEY = "ncmail.pref.theme";
  const at = Number(localStorage.getItem(AT) ?? 0);
  if (at >= THEMES.length) { say("done"); bench.done = true; return; }
  const theme = THEMES[at];
  localStorage.setItem("ncmail.mode", "mail");
  if (localStorage.getItem(KEY) !== theme) { localStorage.setItem(KEY, theme); location.reload(); return; }
  try {
    for (let k = 0; k < 900 && !document.querySelector(".list-scroll .msg-row"); k++) await sleep(100);
    await sleep(800);
    [...document.querySelectorAll(".list-scroll button.msg")].find((b) => b.textContent.includes("400 stories"))?.click();
    for (let k = 0; k < 300 && !document.querySelector("iframe.reader-frame")?.contentDocument?.body?.textContent.includes("Story 1"); k++) await sleep(50);
    await sleep(1500); // fonts, the translucent sidebar
    // the Tauri spike photographs its own page (spike_snapshot); for Electron the driver does it over DevTools
    try { window.__TAURI_INTERNALS__?.invoke("spike_snapshot", { name: `${theme}-tauri` }); } catch {}
    say(`capture ${theme} (data-ncmail-theme=${document.documentElement.dataset.ncmailTheme}, native-chrome=${document.documentElement.classList.contains("native-chrome")})`);
    await sleep(3000); // the driver takes the picture meanwhile
  } catch (e) { say(`failed: ${e?.message ?? e}`); }
  localStorage.setItem(AT, String(at + 1));
  location.reload();
})();
