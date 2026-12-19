// Every view and Settings page in turn, for side-by-side pictures of both shells (docs/history/rust-tauri-plan.md, the Phase 0
// visual baseline). From src-tauri/:  node checks/capture-themes.mjs <dir> views.js
// Each step starts from a fresh page (its place in the list is kept in localStorage across the reloads), gets the screen
// up, says "capture <name>" and waits 3 s for the picture to be taken. Theme: macOS, the one a Mac user sees.
(async () => {
  if (window.__benchStarted) return;
  window.__benchStarted = true;
  const bench = (window.__bench = { lines: [], done: false });
  const say = (m) => { bench.lines.push(m); try { window.__TAURI_INTERNALS__?.invoke("spike_log", { msg: m }); } catch {} };
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const until = async (f, ms = 20_000) => { for (let t = 0; t < ms && !f(); t += 100) await sleep(100); return f(); };
  const byText = (sel, text, root = document) => [...root.querySelectorAll(sel)].find((e) => e.textContent.trim().includes(text));
  const click = async (sel, text, root) => { const e = await until(() => byText(sel, text, root ?? document)) ; if (!e) throw new Error(`no ${sel} "${text}"`); e.click(); await sleep(600); };
  const mailReady = () => until(() => document.querySelector(".list-scroll .msg-row"), 90_000);
  const settings = async () => { await mailReady(); await click("button", "Account & settings"); await until(() => document.querySelector(".settings-nav")); };
  const inSettings = (label) => async () => { await settings(); await click(".settings-nav button", label); };
  const account = (tab) => async () => { await settings(); await click(".settings-nav button", "@"); if (tab) await click(".snav-tabs button", tab); };

  const STEPS = [
    ["mail-list", { mode: "mail" }, mailReady],
    ["mail-reader", { mode: "mail" }, async () => {
      await mailReady();
      [...document.querySelectorAll(".list-scroll button.msg")].find((b) => b.textContent.includes("400 stories"))?.click();
      await until(() => document.querySelector("iframe.reader-frame")?.contentDocument?.body?.textContent.includes("Story 1"));
    }],
    ["compose", { mode: "mail" }, async () => { await mailReady(); await click("button", "New message"); await until(() => document.querySelector(".compose, .composer, [aria-label='New message']")); }],
    ["calendar-week", { mode: "calendar", cal: "week" }, () => until(() => document.querySelector(".tg-col"))],
    ["calendar-month", { mode: "calendar", cal: "month" }, () => sleep(2500)],
    ["calendar-day", { mode: "calendar", cal: "day" }, () => until(() => document.querySelector(".tg-col"))],
    ["calendar-agenda", { mode: "calendar", cal: "agenda" }, () => sleep(2500)],
    ["contacts", { mode: "contacts" }, () => sleep(2500)],
    ["settings-reading", { mode: "mail" }, inSettings("Reading")],
    ["settings-writing", { mode: "mail" }, inSettings("Writing")],
    ["settings-privacy", { mode: "mail" }, inSettings("Notifications and privacy")],
    ["settings-look", { mode: "mail" }, inSettings("Appearance and keyboard")],
    ["settings-nextcloud", { mode: "mail" }, inSettings("Nextcloud")],
    ["settings-dav", { mode: "mail" }, inSettings("Calendars and contacts")],
    ["settings-account", { mode: "mail" }, account(null)],
    ["settings-senders", { mode: "mail" }, account("Sender addresses")],
    ["settings-filters", { mode: "mail" }, account("Filters and vacation")],
    ["settings-labels", { mode: "mail" }, account("Labels and saved searches")],
    ["settings-encryption", { mode: "mail" }, account("Encryption")],
    ["settings-search", { mode: "mail" }, account("Sync and search")],
    ["settings-add", { mode: "mail" }, inSettings("Add account")],
  ];
  const AT = "bench.views.at";
  const at = Number(localStorage.getItem(AT) ?? 0);
  if (at >= STEPS.length) { say("done"); bench.done = true; return; }
  const [name, where, show] = STEPS[at];
  localStorage.setItem(AT, String(at + 1));
  // the setup a step needs goes in before the page starts; a step that changes it reloads once
  const want = { "ncmail.pref.theme": "macos", "ncmail.mode": where.mode, ...(where.cal ? { "ncmail.cal.view": where.cal } : {}) };
  if (Object.entries(want).some(([k, v]) => localStorage.getItem(k) !== v)) {
    for (const [k, v] of Object.entries(want)) localStorage.setItem(k, v);
    localStorage.setItem(AT, String(at));
    location.reload();
    return;
  }
  try {
    await show();
    await sleep(1500); // fonts, pictures, the translucent sidebar
    try { window.__TAURI_INTERNALS__?.invoke("spike_snapshot", { name: `${name}-tauri` }); } catch {}
    say(`capture ${name}`);
    await sleep(3000); // the driver takes the picture meanwhile
  } catch (e) { say(`skipped ${name}: ${e?.message ?? e}`); }
  location.reload();
})();
