// What the shell asks the page to do (brevduva:navigate: a notification's message, a mailto: link, the menu's views and
// Settings), sent the way the shell sends it, and checked in the page. Tauri only (it emits the event as the Rust side
// does); the page's side is the same under Electron. Needs a seeded data folder (BREVDUVA_BENCH_SEED in a bench build). From src-tauri/:
//   BENCH_ONLY=tauri node checks/bench-heavy.mjs <dir> 1 navigate.js
// or with the other in-app checks, on a folder it seeds itself (CI does): node src-tauri/checks/app-checks.mjs
(async () => {
  if (window.__benchStarted) return;
  window.__benchStarted = true;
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
  const text = () => document.body.innerText;
  const fieldsHave = (v) => [...document.querySelectorAll("input, textarea")].some((e) => e.value.includes(v)) || text().includes(v);
  try {
    await wait(() => document.querySelector(".list-scroll [role=option], .list-scroll .row, .msg-row"), "the mail list", 60_000).catch(() => {});
    await sleep(1000);

    // a notification's message: the seeded newsletter, after the 50,000 messages (or as many as app-checks.mjs seeded)
    await send({ message: window.__newsletterId ?? "50001" });
    await wait(() => text().includes("400 stories this week") && document.querySelector(".thread-card"), "the message");
    say("navigate: { message } opened the message in the reader");

    await send({ compose: "navcheck@example.com", subject: "From a mailto link" });
    await wait(() => fieldsHave("navcheck@example.com") && fieldsHave("From a mailto link"), "the composer with the address and subject");
    say("navigate: { compose, subject } opened the composer with both filled in");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await sleep(500);
    const discard = [...document.querySelectorAll("button")].find((b) => /^(Discard|Don't save)$/i.test(b.textContent.trim()));
    discard?.click();
    await sleep(500);

    await send({ view: "calendar" });
    await wait(() => document.querySelector(".cal-group, .tg-col"), "the calendar");
    say("navigate: { view: calendar } showed the calendar");

    await send({ view: "contacts" });
    await wait(() => !document.querySelector(".tg-col") && /contact/i.test(document.querySelector(".layout, main, body").innerText.slice(0, 2000)), "contacts");
    say("navigate: { view: contacts } showed contacts");

    await send({ view: "mail" });
    await send({ settings: true });
    await wait(() => document.querySelector(".settings"), "Settings");
    say("navigate: { settings } opened Settings");
    say("done");
  } catch (e) {
    say(`failed: ${e?.message ?? e}`);
  }
  bench.done = true;
})();
