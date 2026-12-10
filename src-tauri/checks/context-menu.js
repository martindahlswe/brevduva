// The right-click menu on Linux: only spelling suggestions, Copy Link and editing, none of the browser's own items
// (trim_context_menu in main.rs). The script says where to right-click and run.sh's xdotool does it; a bench build
// logs what WebKitGTK offered and what was kept for each click. Linux only:
//   src-tauri/linux/run.sh context-menu
(async () => {
  if (window.__benchStarted) return;
  window.__benchStarted = true;
  const say = (m) => window.__TAURI_INTERNALS__.invoke("spike_log", { msg: m });
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  // where a box is on the screen (no window manager in the container: no frame around the page, which sits under the
  // window's menu bar if it shows one)
  const onScreen = (rect) => {
    const top = window.screenY + (window.outerHeight - window.innerHeight);
    return `${Math.round(window.screenX + rect.left + Math.min(rect.width / 2, 20))} ${Math.round(top + rect.top + rect.height / 2)}`;
  };
  try {
    if (location.search) {
      // the composer: a misspelled word in the message, and a link
      let editor;
      for (let i = 0; i < 100 && !(editor = document.querySelector(".ProseMirror")); i++) await sleep(100);
      editor.focus();
      document.execCommand("insertText", false, "This sentense has a mispeled word. ");
      await sleep(1500);
      const text = [...editor.querySelectorAll("p")].map((p) => p.firstChild).find((n) => n?.nodeType === 3 && n.data.includes("mispeled"));
      const range = document.createRange();
      const at = text.data.indexOf("mispeled");
      range.setStart(text, at); range.setEnd(text, at + 8);
      say(`RIGHT-CLICK ${onScreen(range.getBoundingClientRect())} a misspelled word in the composer (expect guesses, Cut/Copy/Paste)`);
      say("RIGHT-CLICKS READY");
      return;
    }
    for (let i = 0; i < 900 && !document.querySelector(".list-scroll .msg-row"); i++) await sleep(100);
    await sleep(1000);
    say(`RIGHT-CLICK ${onScreen(document.querySelector(".list-scroll .msg-row").getBoundingClientRect())} a message in the list (expect no menu)`);
    const link = [...document.querySelectorAll("a[href^='http']")].find((a) => a.getBoundingClientRect().width > 0);
    if (link) say(`RIGHT-CLICK ${onScreen(link.getBoundingClientRect())} a link (expect Copy Link only)`);
    [...document.querySelectorAll("button")].find((b) => b.textContent.includes("New message")).click();
  } catch (e) { say(`FAIL: ${e?.message ?? e}`); say("RIGHT-CLICKS READY"); }
})();
