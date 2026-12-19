// A long message in the composer window (docs/history/webview-spike.md, finding 14): WebKit lays the whole message out again when
// something above or below the editor changes its height. Times, each until the frame after the change is drawn:
//  - dropping a file on an empty message (the attachment row appears)
//  - then, with three 140 KB tables pasted in: typing at the end, dropping a file, removing it, showing Cc / Bcc
//  - forwarding the seeded 478 KB newsletter: the composer window from its start until the quote is drawn, and typing
// Run with a bench build on a seeded data folder:
//   macOS:  BREVDUVA_SPIKE_DATA=<copy> BREVDUVA_SPIKE_SCRIPT=src-tauri/checks/long-message.js target/release/brevduva
//   Linux:  src-tauri/linux/run.sh run long-message.js
(async () => {
  if (window.__benchStarted) return;
  window.__benchStarted = true;
  const say = (m) => window.__TAURI_INTERNALS__.invoke("spike_log", { msg: m });
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const frame = () => new Promise((r) => requestAnimationFrame(r));
  const wait = async (f, what, ms = 30_000) => {
    const until = performance.now() + ms;
    for (;;) { const v = f(); if (v) return v; if (performance.now() > until) throw new Error(`timed out waiting for ${what}`); await new Promise((r) => setTimeout(r, 2)); }
  };
  // from the action until the change is on screen: the condition holds, then two frames (layout and paint)
  const timed = async (act, until, what) => { const t0 = performance.now(); act(); await wait(until, what); await frame(); await frame(); return performance.now() - t0; };
  const med = (a) => [...a].sort((x, y) => x - y)[Math.floor(a.length / 2)];
  const ms = (v) => `${v.toFixed(0)} ms`;

  try {
    if (!location.search) {
      // the main window: open a composer (a window of its own) and leave the rest to it
      // (the web view keeps localStorage between runs, outside the data folder)
      localStorage.removeItem("long-message:first"); localStorage.removeItem("long-message:forward");
      const button = (t) => [...document.querySelectorAll("button")].find((b) => b.textContent.includes(t));
      await wait(() => button("New message"), "the New message button", 90_000);
      await sleep(1500);
      button("New message").click();
      await wait(() => localStorage.getItem("long-message:first"), "the first composer", 300_000);
      // then forward the newsletter
      const row = await wait(() => [...document.querySelectorAll("button.msg")].find((b) => b.textContent.includes("400 stories")), "the newsletter's row");
      row.click();
      const fwd = await wait(() => [...document.querySelectorAll("button")].find((b) => /^Forward$/.test(b.getAttribute("aria-label") ?? b.title ?? b.textContent.trim())), "Forward", 60_000);
      await sleep(1500);
      localStorage.setItem("long-message:forward", "1");
      fwd.click();
      return;
    }
    if (localStorage.getItem("long-message:forward")) {
      const ed = await wait(() => document.querySelector(".ProseMirror"), "the editor");
      await wait(() => ed.textContent.length > 20_000, "the quote");
      await frame(); await frame();
      say(`forward of the newsletter: the composer window drawn with its ${Math.round(ed.textContent.length / 1000)}k-character quote ${ms(performance.now())} after it started loading`);
      ed.focus();
      const keys = [];
      for (let i = 0; i < 30; i++) {
        const before = ed.textContent.length;
        keys.push(await timed(() => document.execCommand("insertText", false, "x"), () => ed.textContent.length > before, "the key"));
      }
      say(`forward: a keystroke above the quote drawn in ${ms(med(keys))} (median of 30, worst ${ms(Math.max(...keys))})`);
      say("done");
      return;
    }
    const editor = await wait(() => document.querySelector(".ProseMirror"), "the editor");
    const dialog = document.querySelector(".compose-win");
    await sleep(1000);
    const chips = () => dialog.querySelectorAll(".att-name").length;
    let n = 0;
    const drop = () => {
      const dt = new DataTransfer();
      dt.items.add(new File([new Uint8Array(1024).fill(1)], `long-${++n}.txt`, { type: "text/plain" }));
      dialog.dispatchEvent(new DragEvent("drop", { dataTransfer: dt, bubbles: true, cancelable: true }));
    };
    const removeAll = async () => {
      for (const b of [...dialog.querySelectorAll("button[aria-label^='Remove ']")]) b.click();
      await wait(() => chips() === 0, "the chips to go");
      await frame(); await frame();
    };

    const empty = [];
    for (let i = 0; i < 3; i++) { empty.push(await timed(drop, () => chips() === 1, "the chip")); await sleep(300); await removeAll(); await sleep(300); }
    say(`empty message: a dropped file's row drawn in ${ms(med(empty))} (median of 3)`);

    editor.focus();
    const rows = Array.from({ length: 300 }, (_, i) => `<tr><td style="padding:4px;border:1px solid #ccc"><b>Row ${i}</b></td><td style="padding:4px;border:1px solid #ccc">${"Pasted text from a spreadsheet or web page. ".repeat(8)}</td></tr>`).join("");
    for (let k = 1; k <= 3; k++) {
      const dt = new DataTransfer();
      dt.setData("text/html", `<table>${rows}</table><p>PASTE-${k}</p>`);
      dt.setData("text/plain", `${"Row Pasted text from a spreadsheet or web page. ".repeat(2400)}PASTE-${k}`);
      let js = 0, layout = 0;
      const t = await timed(() => {
        const t0 = performance.now();
        editor.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
        js = performance.now() - t0;
        void editor.offsetHeight; // the layout, forced here so it can be timed
        layout = performance.now() - t0 - js;
      }, () => editor.textContent.includes(`PASTE-${k}`), "the paste");
      say(`paste ${k} of 140 KB: drawn in ${ms(t)} (${ms(js)} in the editor's code, ${ms(layout)} layout, the rest drawing)`);
      await sleep(500);
    }
    await sleep(1500);

    const keys = [];
    for (let i = 0; i < 30; i++) {
      const before = editor.textContent.length;
      keys.push(await timed(() => document.execCommand("insertText", false, "x"), () => editor.textContent.length > before, "the key"));
    }
    say(`long message: a keystroke at the end drawn in ${ms(med(keys))} (median of 30, worst ${ms(Math.max(...keys))})`);

    const long = [], gone = [];
    for (let i = 0; i < 3; i++) {
      long.push(await timed(drop, () => chips() === 1, "the chip"));
      await sleep(300);
      gone.push(await timed(() => dialog.querySelector("button[aria-label^='Remove ']").click(), () => chips() === 0, "the chip to go"));
      await sleep(300);
    }
    say(`long message: a dropped file's row drawn in ${ms(med(long))}, its removal in ${ms(med(gone))} (medians of 3)`);

    const cc = [...dialog.querySelectorAll("button")].find((b) => b.textContent.trim() === "Cc / Bcc");
    if (cc) say(`long message: Cc and Bcc rows drawn in ${ms(await timed(() => cc.click(), () => dialog.querySelectorAll(".rcpt-row").length >= 4, "Cc and Bcc"))}`);
    localStorage.setItem("long-message:first", "1");
    say("first composer done");
  } catch (e) { say(`FAIL: ${e?.message ?? e}`); say("done"); }
})();
