// What the shell asks the page to do (brevduva:navigate: a notification's message, a mailto: link, the menu's views and
// Settings), sent the way the shell sends it, and checked in the page; the composer and Settings in the windows of their
// own that they open in (popout.ts). Tauri only (it emits the event as the Rust side does). Needs a seeded data folder
// (BREVDUVA_BENCH_SEED in a bench build). From src-tauri/:
//   BENCH_ONLY=tauri node checks/bench-heavy.mjs <dir> 1 navigate.js
// or with the other in-app checks, on a folder it seeds itself (CI does): node src-tauri/checks/app-checks.mjs
(async () => {
  if (window.__benchStarted) return;
  window.__benchStarted = true;
  const KEY = "navigate-check:";
  const text = () => document.body?.innerText ?? "";
  // In the windows the app opens (it gives them this script too): says what is drawn there, through localStorage, until
  // the main window's half has seen what it waits for and answers that this window can close.
  if (location.search) {
    const kind = new URLSearchParams(location.search).has("settings") ? "settings" : "compose";
    for (let i = 0; i < 600 && !localStorage.getItem(`${KEY}${kind}:seen`); i++) {
      const fields = [...document.querySelectorAll("input, textarea")].map((e) => e.value);
      localStorage.setItem(`${KEY}${kind}`, JSON.stringify({ drawn: !!document.querySelector(".compose-win, .settings"), text: [...fields, text()].join("\n") }));
      await new Promise((r) => setTimeout(r, 100));
    }
    window.close();
    return;
  }
  for (const k of Object.keys(localStorage)) if (k.startsWith(KEY)) localStorage.removeItem(k);
  const bench = (window.__bench = { lines: [], done: false });
  const say = (m) => { bench.lines.push(m); window.__TAURI_INTERNALS__.invoke("spike_log", { msg: m }); };
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const wait = async (f, what, ms = 20_000) => {
    const until = performance.now() + ms;
    for (;;) {
      if (f()) return;
      if (performance.now() > until) throw new Error(`timed out waiting for ${what}`);
      await sleep(50);
    }
  };
  const send = (open) => window.__TAURI__.event.emit("brevduva:navigate", open);
  /** Waits for a window of `kind` that shows each of `words`, then lets it close. */
  const windowWith = async (kind, words, what) => {
    const shows = () => { const w = JSON.parse(localStorage.getItem(KEY + kind) ?? "null"); return w?.drawn && words.every((v) => w.text.includes(v)); };
    await wait(shows, what);
    localStorage.setItem(`${KEY}${kind}:seen`, "1");
  };
  try {
    await wait(() => document.querySelector(".list-scroll .msg-row"), "the mail list", 60_000);
    await sleep(1000);

    // a notification's message: the seeded newsletter, after the 50,000 messages (or as many as app-checks.mjs seeded)
    await send({ message: window.__newsletterId ?? "50001" });
    await wait(() => text().includes("400 stories this week") && document.querySelector(".thread-card"), "the message");
    say("navigate: { message } opened the message in the reader");

    await send({ compose: "navcheck@example.com", subject: "From a mailto link" });
    await windowWith("compose", ["navcheck@example.com", "From a mailto link"], "the composer's window with the address and subject");
    say("navigate: { compose, subject } opened the composer in its window with both filled in");

    await send({ view: "calendar" });
    await wait(() => document.querySelector(".cal-main"), "the calendar");
    say("navigate: { view: calendar } showed the calendar");

    await send({ view: "contacts" });
    await wait(() => document.querySelector(".con-main") && !document.querySelector(".cal-main"), "contacts");
    say("navigate: { view: contacts } showed contacts");

    await send({ view: "mail" });
    await send({ settings: true });
    await windowWith("settings", [], "Settings' window");
    say("navigate: { settings } opened Settings in its window");
    say("done");
  } catch (e) {
    say(`failed: ${e?.message ?? e}`);
  }
  bench.done = true;
})();
