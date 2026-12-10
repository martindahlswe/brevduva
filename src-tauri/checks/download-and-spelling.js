// Run with a development build:
//   BREVDUVA_SPIKE_DOWNLOADS=<folder> BREVDUVA_SPIKE_SCRIPT=checks/download-and-spelling.js cargo run
// 1. A download the way "Download" on an attachment works: the page goes to a same-origin address answered with
//    Content-Disposition: attachment (the proxy's test route), and the download handler saves it.
// 2. View > Mail and File > New Message through the menu's own handler (spike_menu), then a mailto: link, then misspelled words typed into the editor,
//    to see whether the webview marks them (take a screenshot of the window afterwards).
(async () => {
  const log = (msg) => window.__TAURI_INTERNALS__.invoke("spike_log", { msg: String(msg) });
  if (window.__spikeRan) return; window.__spikeRan = true;
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  await sleep(1000);

  log("download: going to /__brevduva/test-download");
  window.location.href = "/__brevduva/test-download";
  await sleep(2000);
  log(`download: the page is still ${location.pathname} (a download, not a navigation)`);

  // what the page receives from the app, to tell "not delivered" from "delivered but not shown"
  try { await window.__TAURI__.event.listen("brevduva:navigate", (e) => log(`menu path: the page got brevduva:navigate ${JSON.stringify(e.payload)}`)); log("listen: ok"); }
  catch (e) { log(`listen: refused: ${e}`); }
  log(`before: settings open=${!!document.querySelector(".settings, [class*=settings]")} composers=${document.querySelectorAll(".ProseMirror").length}`);
  await window.__TAURI_INTERNALS__.invoke("spike_menu", { id: "view-mail" });
  await window.__TAURI_INTERNALS__.invoke("spike_menu", { id: "new-message" });
  log("menu path: picked View > Mail, then File > New Message");
  await sleep(1000);
  // File > New Message sends {compose: ""}, which App.tsx ignores (an ncmail bug, under Electron too): a mailto: link
  // goes through the navigation handler and opens the composer with an address
  document.querySelector(".settings-close")?.click(); // with no account the app opens on Settings
  await sleep(500);
  if (!document.querySelector(".ProseMirror")) {
    location.href = "mailto:someone@example.com,other@example.com?subject=Spelling%20check&body=Body%20from%20the%20link";
    log("mailto path: followed a mailto: link");
  }
  let editor = null;
  for (let i = 0; i < 30 && !editor; i++) { await sleep(200); editor = document.querySelector(".ProseMirror[contenteditable=true]"); }
  log(`menu path: the composer ${editor ? "opened" : "did not open"} (editors on the page: ${document.querySelectorAll(".ProseMirror").length})`);
  if (!editor) return;
  editor.focus();
  document.execCommand("insertText", false, "Thiss sentense has sevral mispeled wordz in it. ");
  await sleep(1500); // the spellchecker marks words a moment after typing
  log(`spelling: editor spellcheck=${editor.spellcheck} attribute=${editor.getAttribute("spellcheck")} text="${editor.textContent.slice(0, 60)}"`);
})();
