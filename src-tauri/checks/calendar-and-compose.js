// The calendar and the composer under load (docs/history/webview-spike.md), run inside the page in both shells, as
// heavy-screens.js is: node checks/bench-heavy.mjs <dir> [runs] calendar-and-compose.js
// Needs a seeded data folder (until 1.3 from legacy/seed.mjs; BREVDUVA_BENCH_SEED seeds the Inbox, not the events) (303 events this week, 2,703 over three months).
//
//  1. Calendar: the week view from the click on Calendar until its events are drawn, then scrolling its hours; the
//     month view and the day view from the click on their buttons
//  2. Composer: from New message until the editor is ready (it loads on demand); typing 300 characters one at a time,
//     each timed until the next frame; pasting 150 KB of HTML; dropping three 2 MB files, until they're uploaded
// IME needs a person and isn't covered.
(async () => {
  if (window.__benchStarted) return;
  window.__benchStarted = true;
  const bench = (window.__bench = { lines: [], done: false });
  const say = (m) => {
    bench.lines.push(m);
    try { window.__TAURI_INTERNALS__?.invoke("spike_log", { msg: m }); } catch { /* Electron: read from window.__bench */ }
  };
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const frame = () => new Promise((r) => requestAnimationFrame(r));
  const wait = async (f, what, ms = 60_000) => {
    const until = performance.now() + ms;
    for (;;) {
      const v = f();
      if (v) return v;
      if (performance.now() > until) throw new Error(`timed out waiting for ${what}`);
      await sleep(8);
    }
  };
  const stats = (ts) => {
    const s = [...ts].sort((a, b) => a - b);
    const q = (p) => s[Math.min(s.length - 1, Math.floor(p * s.length))];
    return `median ${q(0.5).toFixed(1)} ms, p95 ${q(0.95).toFixed(1)} ms, max ${s[s.length - 1].toFixed(1)} ms`;
  };
  const button = (root, text) => [...root.querySelectorAll("button")].find((b) => b.textContent.trim() === text);
  const timed = async (what, act, ready) => {
    const t0 = performance.now();
    act();
    const v = await wait(ready, what);
    await frame();
    return { v, ms: performance.now() - t0 };
  };

  try {
    await wait(() => document.querySelector(".list-scroll .msg-row"), "the mail list", 90_000);
    await sleep(2000);

    // 1. Calendar, week view
    const week = await timed("the week's events", () => button(document.querySelector(".header") ?? document, "Calendar").click(),
      () => document.querySelectorAll(".tg-event").length >= 250 && document.querySelectorAll(".tg-event"));
    say(`calendar week: ${week.v.length} events drawn ${week.ms.toFixed(0)} ms after clicking Calendar`);
    await sleep(1000);
    const grid = document.querySelector(".tg-scroll");
    if (grid) {
      grid.scrollTop = 0;
      const ts = [];
      let last = await frame();
      for (let dir = 1, end = last + 4000; ;) {
        grid.scrollTop += 40 * dir;
        if (grid.scrollTop + grid.clientHeight >= grid.scrollHeight - 1) dir = -1;
        if (grid.scrollTop <= 0) dir = 1;
        const t = await frame();
        ts.push(t - last);
        last = t;
        if (t > end) break;
      }
      say(`calendar week scroll: ${ts.length} frames in 4 s, ${stats(ts)}`);
    }
    const views = document.querySelector('[aria-label="View"]');
    const month = await timed("the month's events", () => button(views, "Month").click(),
      () => document.querySelectorAll(".mg-more").length >= 15 && document.querySelectorAll(".ev-chip")); // two a day, then "N more"
    say(`calendar month: ${month.v.length} event chips and ${document.querySelectorAll(".mg-more").length} "more" buttons drawn ${month.ms.toFixed(0)} ms after clicking Month`);
    await sleep(1000);
    const day = await timed("the day's events", () => button(views, "Day").click(),
      () => document.querySelectorAll(".tg-col").length === 1 && document.querySelectorAll(".tg-event").length >= 40 && document.querySelectorAll(".tg-event")); // one day column
    say(`calendar day: ${day.v.length} events drawn ${day.ms.toFixed(0)} ms after clicking Day`);
    button(views, "Week").click();
    await sleep(1000);

    // 2. Composer
    button(document.querySelector(".header") ?? document, "Mail").click();
    await wait(() => document.querySelector(".fab"), "the mail view");
    await sleep(1000);
    const open = await timed("the composer's editor", () => document.querySelector(".fab").click(),
      () => document.querySelector('[aria-label="New message"] .ProseMirror'));
    say(`composer: the editor ready ${open.ms.toFixed(0)} ms after New message`);
    const editor = open.v;
    const dialog = editor.closest('[aria-label="New message"]');
    editor.focus();
    await sleep(500);

    const text = "The quick brown fox jumps over the lazy dog. Pack my box with five dozen liquor jugs! ".repeat(4).slice(0, 300);
    const keys = [];
    for (const ch of text) {
      const t0 = performance.now();
      document.execCommand("insertText", false, ch);
      await frame();
      keys.push(performance.now() - t0);
    }
    const typed = editor.textContent.includes(text.slice(-20).trim());
    say(`composer typing: 300 characters, each until the next frame: ${stats(keys)}${typed ? "" : " (the text didn't arrive!)"}`);

    // a small paste first: does any first paste pay a one-time cost, or only a big one?
    {
      const w0 = performance.now();
      const dw = new DataTransfer();
      dw.setData("text/html", "<p><b>Warm</b> up</p><table><tr><td>a</td><td>b</td></tr></table><p>WARM-END</p>");
      dw.setData("text/plain", "WARM-END");
      editor.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dw, bubbles: true, cancelable: true }));
      await wait(() => editor.textContent.includes("WARM-END"), "the small paste");
      await frame();
      say(`composer small paste: drawn ${(performance.now() - w0).toFixed(0)} ms after pasting`);
      await sleep(500);
    }
    const rows = Array.from({ length: 300 }, (_, i) => `<tr><td style="padding:4px;border:1px solid #ccc"><b>Row ${i}</b></td><td style="padding:4px;border:1px solid #ccc">${"Pasted text from a spreadsheet or web page. ".repeat(8)}</td></tr>`).join("");
    const html = `<table>${rows}</table><p>PASTE-END</p>`;
    let how = "a paste event";
    const p0 = performance.now();
    try {
      const dt = new DataTransfer();
      dt.setData("text/html", html);
      dt.setData("text/plain", "PASTE-END");
      editor.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
      bench.pasteSync = performance.now() - p0; // the editor's own work (parsing, the transaction, the DOM update)
      void editor.offsetHeight;
      bench.pasteLayout = performance.now() - p0 - bench.pasteSync; // the browser laying out the result
    } catch { how = "insertHTML"; document.execCommand("insertHTML", false, html); }
    if (!editor.textContent.includes("PASTE-END") && how === "a paste event") {
      await frame();
      if (!editor.textContent.includes("PASTE-END")) { how = "insertHTML (the paste event carried nothing)"; document.execCommand("insertHTML", false, html); }
    }
    await wait(() => editor.textContent.includes("PASTE-END"), "the pasted HTML");
    await frame();
    say(`composer paste: ${Math.round(html.length / 1024)} KB of HTML drawn ${(performance.now() - p0).toFixed(0)} ms after pasting (through ${how}; ${bench.pasteSync?.toFixed(0)} ms in the editor's own code, ${bench.pasteLayout?.toFixed(0)} ms laying it out, the rest drawing)`);

    // the same paste with spellchecking off in the editor, to see what checking the pasted text costs
    editor.spellcheck = false;
    editor.setAttribute("spellcheck", "false");
    await sleep(500);
    const q0 = performance.now();
    const dt2 = new DataTransfer();
    dt2.setData("text/html", html.replace("PASTE-END", "PASTE-TWO"));
    dt2.setData("text/plain", "PASTE-TWO");
    editor.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt2, bubbles: true, cancelable: true }));
    await wait(() => editor.textContent.includes("PASTE-TWO"), "the second paste");
    await frame();
    say(`composer paste without spellchecking: drawn ${(performance.now() - q0).toFixed(0)} ms after pasting`);
    editor.spellcheck = true;
    editor.setAttribute("spellcheck", "true");
    // and once more with it on again: slow again means the spellchecker, not a first-time cost
    await sleep(500);
    const r0 = performance.now();
    const dt3 = new DataTransfer();
    dt3.setData("text/html", html.replace("PASTE-END", "PASTE-THREE"));
    dt3.setData("text/plain", "PASTE-THREE");
    editor.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt3, bubbles: true, cancelable: true }));
    await wait(() => editor.textContent.includes("PASTE-THREE"), "the third paste");
    await frame();
    say(`composer paste with spellchecking on again: drawn ${(performance.now() - r0).toFixed(0)} ms after pasting`);

    const dt = new DataTransfer();
    for (let i = 1; i <= 3; i++) dt.items.add(new File([new Uint8Array(2 * 1024 * 1024).fill(i)], `bench-${i}.bin`, { type: "application/octet-stream" }));
    const d0 = performance.now();
    dialog.dispatchEvent(new DragEvent("drop", { dataTransfer: dt, bubbles: true, cancelable: true }));
    await wait(() => dialog.querySelectorAll(".att-name").length >= 3, "the dropped files' chips", 10_000);
    const shown = performance.now() - d0;
    await wait(() => dialog.querySelectorAll(".att-name").length >= 3 && !dialog.querySelector(".att-bar"), "the uploads", 60_000);
    const failed = [...dialog.querySelectorAll(".att.err")].map((e) => e.title);
    say(failed.length
      ? `composer drop: three 2 MB files shown ${shown.toFixed(0)} ms after the drop, but ${failed.length} uploads failed: ${failed[0]}`
      : `composer drop: three 2 MB files shown ${shown.toFixed(0)} ms after the drop, uploaded by ${(performance.now() - d0).toFixed(0)} ms`);
    say("done");
  } catch (e) {
    const views = document.querySelector('[aria-label="View"]');
    say(`failed: ${e?.message ?? e} (on screen: ${document.querySelectorAll(".tg-col").length} day columns, ${document.querySelectorAll(".tg-event").length} events, ${document.querySelectorAll(".ev-chip").length} chips; view buttons: ${views ? [...views.querySelectorAll("button")].map((b) => b.textContent.trim() + (b.getAttribute("aria-pressed") === "true" || b.classList.contains("on") ? "*" : "")).join(" ") : "none"}; ${new Date().toString()})`);
  }
  bench.done = true;
})();
