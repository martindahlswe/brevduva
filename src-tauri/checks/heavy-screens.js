// The heavy-screen timings (docs/history/webview-spike.md), run inside the page so both shells run the very same code: in the
// Tauri spike through its test hook, in Electron through the DevTools protocol (checks/bench-heavy.mjs does both).
// Needs a seeded data folder (a bench build with BREVDUVA_BENCH_SEED=50000, core/src/seed.rs: 50,000 messages and a heavy newsletter at the top).
//
// It reports with spike_log where there is one, and leaves everything in window.__bench (done: true at the end):
//  1. the list: when its first rows show, after the page started loading (and the wall clock, for launch-to-list)
//  2. scrolling: 8 s of steady scrolling, a fixed distance each frame; frame times from requestAnimationFrame
//  3. a jump: to the end of the loaded rows, and the time until rows are drawn there
//  4. the reader: from clicking the newsletter until its 478 KB of HTML has loaded in the reader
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
  const wait = async (f, what, ms = 90_000) => {
    const until = performance.now() + ms;
    for (;;) {
      const v = f();
      if (v) return v;
      if (performance.now() > until) throw new Error(`timed out waiting for ${what}`);
      await sleep(16);
    }
  };
  const stats = (ts) => {
    const s = [...ts].sort((a, b) => a - b);
    const q = (p) => s[Math.min(s.length - 1, Math.floor(p * s.length))];
    const median = q(0.5);
    return { frames: s.length, median: +median.toFixed(1), p95: +q(0.95).toFixed(1), max: +s[s.length - 1].toFixed(1),
      dropped: ts.filter((t) => t > median * 1.5).length };
  };

  try {
    // 1. the list
    const sc = await wait(() => {
      const s = document.querySelector(".list-scroll");
      return s && s.querySelector(".msg-row") ? s : null;
    }, "the message list");
    bench.listAt = Date.now();
    say(`list: first rows ${performance.now().toFixed(0)} ms after the page started loading (at ${bench.listAt})`);
    await wait(() => sc.scrollHeight > sc.clientHeight * 20, "more than one page of rows");
    await sleep(3000); // the second page and idle work settle

    // 2. steady scrolling
    const step = 120;
    const ts = [];
    let last = await frame();
    const end = last + 8000;
    for (;;) {
      sc.scrollTop += step;
      const t = await frame();
      ts.push(t - last);
      last = t;
      if (t > end) break;
    }
    const s = stats(ts);
    const rowH = sc.querySelector(".msg-row")?.getBoundingClientRect().height || 1;
    say(`scroll: ${s.frames} frames in 8 s (${(s.frames / 8).toFixed(0)} per second), frame time median ${s.median} ms, p95 ${s.p95} ms, max ${s.max} ms, ${s.dropped} slow frames (over 1.5× the median); ${Math.round(sc.scrollTop / rowH)} rows down, ${Math.round(sc.scrollHeight / rowH)} rows loaded`);

    // 2b. a fast scroll, as with a flick of the trackpad: the list must load further pages as it goes
    const fs = [];
    let fl = await frame();
    const fend = fl + 8000;
    for (;;) {
      sc.scrollTop += 1500;
      const t = await frame();
      fs.push(t - fl);
      fl = t;
      if (t > fend) break;
    }
    const f = stats(fs);
    say(`fast scroll: ${f.frames} frames in 8 s, median ${f.median} ms, p95 ${f.p95} ms, max ${f.max} ms, ${f.dropped} slow frames; ${Math.round(sc.scrollTop / rowH)} rows down, ${Math.round(sc.scrollHeight / rowH)} rows loaded, ${sc.querySelectorAll(".msg-row").length} rows in the page`);

    // 3. a jump to the end of what's loaded
    const t0 = performance.now();
    sc.scrollTop = sc.scrollHeight;
    await frame();
    await wait(() => [...sc.querySelectorAll(".msg-row")].some((r) => {
      const b = r.getBoundingClientRect(), v = sc.getBoundingClientRect();
      return b.bottom > v.top && b.top < v.bottom;
    }), "rows after the jump");
    await frame();
    say(`jump: rows drawn ${(performance.now() - t0).toFixed(0)} ms after jumping ${Math.round(sc.scrollTop / rowH)} rows down`);

    // 4. the reader with the newsletter
    sc.scrollTop = 0;
    await sleep(1500);
    const btn = await wait(() => [...sc.querySelectorAll("button.msg")].find((b) => b.textContent.includes("400 stories")), "the newsletter's row");
    const r0 = performance.now();
    btn.click();
    await wait(() => {
      const f = document.querySelector("iframe.reader-frame");
      const d = f?.contentDocument;
      return d && d.readyState === "complete" && d.body && d.body.textContent.includes("Story 400") ? f : null;
    }, "the newsletter in the reader");
    const loaded = performance.now() - r0;
    await frame();
    await frame();
    say(`reader: the newsletter loaded ${loaded.toFixed(0)} ms after the click, drawn by ${(performance.now() - r0).toFixed(0)} ms`);

    // and scrolling the newsletter itself (the reader scrolls its pane, not the iframe)
    const pane = (() => { let el = document.querySelector("iframe.reader-frame"); while (el && el !== document.body) { el = el.parentElement; if (el && el.scrollHeight > el.clientHeight + 50 && getComputedStyle(el).overflowY !== "visible") return el; } return null; })();
    if (pane) {
      const rs = [];
      let l = await frame();
      const e2 = l + 4000;
      for (;;) { pane.scrollTop += 80; const t = await frame(); rs.push(t - l); l = t; if (t > e2 || pane.scrollTop + pane.clientHeight >= pane.scrollHeight - 2) break; }
      const r = stats(rs);
      say(`reader scroll: ${r.frames} frames, median ${r.median} ms, p95 ${r.p95} ms, max ${r.max} ms, ${r.dropped} slow frames`);
    } else say("reader scroll: no scrolling pane found");
    const mem = performance.memory ? ` (JS heap ${Math.round(performance.memory.usedJSHeapSize / 2 ** 20)} MB)` : "";
    say(`done${mem}`);
  } catch (e) {
    say(`failed: ${e?.message ?? e}`);
  }
  bench.done = true;
})();
