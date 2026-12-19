// Where a dropped file's time goes (docs/history/webview-spike.md, finding 14): making the files, a drop event carrying them
// with no handler, and the upload itself (XMLHttpRequest with FormData, as uploadFile() in the page does), one 2 MB file
// and three at once. Run in both shells: node checks/bench-heavy.mjs <dir> 1 upload-probe.js
(async () => {
  if (window.__benchStarted) return;
  window.__benchStarted = true;
  const bench = (window.__bench = { lines: [], done: false });
  const say = (m) => { bench.lines.push(m); try { window.__TAURI_INTERNALS__?.invoke("spike_log", { msg: m }); } catch {} };
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const file = (i) => new File([new Uint8Array(2 * 1024 * 1024).fill(i)], `probe-${i}.bin`, { type: "application/octet-stream" });
  const upload = (f) => new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open("POST", "/api/uploads");
    xhr.onload = () => (xhr.status < 300 ? resolve(xhr.status) : reject(new Error(`status ${xhr.status}`)));
    xhr.onerror = () => reject(new Error("network error"));
    const fd = new FormData(); fd.append("file", f, f.name);
    xhr.send(fd);
  });
  try {
    for (let k = 0; k < 600 && !document.querySelector(".list-scroll .msg-row"); k++) await sleep(100);
    await sleep(2000);
    let t = performance.now();
    const files = [file(1), file(2), file(3)];
    const dt = new DataTransfer();
    for (const f of files) dt.items.add(f);
    say(`probe: three 2 MB files made in ${(performance.now() - t).toFixed(0)} ms`);
    t = performance.now();
    document.body.dispatchEvent(new DragEvent("drop", { dataTransfer: dt, bubbles: true, cancelable: true }));
    const got = dt.files.length;
    say(`probe: a drop event with them, no handler: ${(performance.now() - t).toFixed(0)} ms (${got} files in it)`);
    for (let round = 1; round <= 3; round++) {
      t = performance.now();
      await upload(file(10 + round));
      const one = performance.now() - t;
      t = performance.now();
      await Promise.all([file(20), file(21), file(22)].map(upload));
      say(`probe round ${round}: one 2 MB upload ${one.toFixed(0)} ms, three at once ${(performance.now() - t).toFixed(0)} ms`);
    }
    // the composer's own drop: the event itself, the page's thread free again, the chips drawn
    document.querySelector(".fab").click();
    let dialog;
    for (let k = 0; k < 300 && !(dialog = document.querySelector('[aria-label="New message"] .ProseMirror')?.closest('[aria-label="New message"]')); k++) await sleep(20);
    await sleep(1000);
    const dt2 = new DataTransfer();
    for (const f of [file(31), file(32), file(33)]) dt2.items.add(f);
    let chips = 0;
    const mo = new MutationObserver(() => { if (!chips && dialog.querySelector(".att-name")) chips = performance.now(); });
    mo.observe(dialog, { childList: true, subtree: true });
    t = performance.now();
    let free = 0;
    setTimeout(() => { free = performance.now(); }, 0);
    dialog.dispatchEvent(new DragEvent("drop", { dataTransfer: dt2, bubbles: true, cancelable: true }));
    const sync = performance.now() - t;
    for (let k = 0; k < 500 && !(chips && free); k++) await sleep(5);
    mo.disconnect();
    say(`probe composer drop: the event ${sync.toFixed(0)} ms, the thread free at ${(free - t).toFixed(0)} ms, chips in the page at ${(chips - t).toFixed(0)} ms`);
    t = performance.now();
    await fetch("/api/health");
    say(`probe: a small request ${(performance.now() - t).toFixed(0)} ms`);
    say("done");
  } catch (e) { say(`failed: ${e?.message ?? e}`); }
  bench.done = true;
})();
