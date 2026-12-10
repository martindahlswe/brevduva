// Linux: Make Brevduva the Default Mail App (the menu's item, through spike_menu), then a mailto: link opened by the
// system (xdg-open, as a browser does) starts a new message to that address. inside.sh default-mail closes the dialog
// that says it worked and opens the link.
(async () => {
  if (window.__benchStarted) return;
  window.__benchStarted = true;
  const inv = (c, a) => window.__TAURI_INTERNALS__.invoke(c, a || {});
  const say = (m) => inv("spike_log", { msg: m });
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  if (location.search) {
    // the composer window the link opened
    for (let t = 0; t < 30_000 && !document.querySelector(".rcpt-chip"); t += 200) await sleep(200);
    const to = [...document.querySelectorAll(".rcpt-chip span")].map((s) => s.textContent).join(", ");
    const subject = document.querySelector('input[aria-label="Subject"]')?.value ?? "";
    await say(`new message: to ${to || "nobody"}, subject "${subject}"`);
    return;
  }
  for (let t = 0; t < 120_000 && !document.querySelector(".header"); t += 200) await sleep(200);
  await say("making it the default");
  inv("spike_menu", { id: "make-default" }).then(() => say("menu item done"), (e) => say(`menu item: ${e}`));
})();
