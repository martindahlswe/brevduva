// A file up and down again through the app's own scheme (adapters/tauri): the page uploads 2 MB the way a dropped file
// goes (FormData, POST /api/uploads), then fetches it back and downloads it the way "Download" on an attachment works
// (the page goes to the address, answered with Content-Disposition: attachment, and the download handler saves it).
// Needs BREVDUVA_SPIKE_DOWNLOADS=<folder> (development or bench builds). The check (checks/scheme-files.mjs) compares the
// downloaded file with what was sent.
(async () => {
  if (window.__updown) return;
  window.__updown = true;
  const inv = (c, a) => window.__TAURI_INTERNALS__.invoke(c, a || {});
  const say = (msg) => inv("spike_log", { msg });
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  for (let t = 0; t < 60000 && !document.querySelector(".header"); t += 200) await sleep(200);
  try {
    // bytes anyone can make again: i * 7 mod 251
    const bytes = new Uint8Array(2 * 1024 * 1024).map((_, i) => (i * 7) % 251);
    const form = new FormData();
    form.append("file", new File([bytes], "scheme-check.bin", { type: "application/octet-stream" }));
    // the page's uploads carry the app's header (ui/src/api.ts); without it the app refuses one
    const refused = await fetch("/api/uploads", { method: "POST", body: form });
    await say(`without the app's header ${refused.status}`);
    const up = await fetch("/api/uploads", { method: "POST", body: form, headers: { "x-brevduva-app": "1" } });
    const made = await up.json();
    await say(`uploaded ${up.status} ${made.id ? "with an id" : JSON.stringify(made)}`);
    const back = new Uint8Array(await (await fetch(`/api/uploads/${made.id}`)).arrayBuffer());
    await say(`fetched back ${back.length === bytes.length && back.every((b, i) => b === bytes[i]) ? "the same" : `different (${back.length} bytes)`}`);
    window.location.href = `/api/uploads/${made.id}`;
    await sleep(5000);
    await say(`still on the page ${location.pathname === "/" || !location.pathname.startsWith("/api/")}`);
  } catch (e) {
    await say(`error ${e}`);
  }
  await say("done");
  await inv("spike_menu", { id: "tray-quit" });
})();
