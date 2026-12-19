// Makes the menu bar and tray icons in assets/tray/ from assets/trayTemplate.svg and assets/icon.svg. They are PNGs because
// Electron's tray took no SVG (the Tauri shell builds them in: src-tauri/src/tray.rs). Run when either SVG changes, and
// commit the result:
//   electron scripts/tray-icons.cjs
// Electron is no longer one of the repository's dependencies: install it in a folder outside the repository and run
// its binary on this file. (A generator that needs only Node would be better; until then, this one draws on a canvas.)
// - trayTemplate.png, @2x: the Mac menu bar icon (a template image).
// - tray.png, @2x: the Windows and Linux tray icon; tray-<n>.png, @2x: the same with a count (1 to 9, and 9+).
// - overlay-<n>.png, @2x: the count alone, for the Windows taskbar button.
const { app, BrowserWindow } = require("electron");
const { readFileSync, writeFileSync, mkdirSync } = require("node:fs");
const { join } = require("node:path");

const build = join(__dirname, "..", "assets");
const out = join(build, "tray");
const svg = (f) => `data:image/svg+xml;base64,${readFileSync(join(build, f)).toString("base64")}`;
const counts = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "9+"];

// draws in the page: an image (or none) scaled into size×size, with a count badge in the top right corner (or none)
const draw = async (w, src, size, count, badgeOnly) => {
  const url = await w.webContents.executeJavaScript(`(async () => {
    const c = document.createElement("canvas"); c.width = c.height = ${size};
    const g = c.getContext("2d");
    const src = ${JSON.stringify(src)};
    if (src) { const i = new Image(); i.src = src; await i.decode(); g.drawImage(i, 0, 0, ${size}, ${size}); }
    const count = ${JSON.stringify(count)};
    if (count) {
      const s = ${size}, r = ${badgeOnly} ? s / 2 : s * 0.3, wide = count.length > 1;
      const cx = ${badgeOnly} ? s / 2 : s - r, cy = ${badgeOnly} ? s / 2 : r;
      g.fillStyle = "#c42b1c";
      g.beginPath();
      if (wide && !${badgeOnly}) { g.roundRect(s - r * 2.6, 0, r * 2.6, r * 2, r); } else g.arc(cx, cy, r, 0, Math.PI * 2);
      g.fill();
      g.fillStyle = "#fff";
      g.font = "700 " + Math.round(r * (wide ? 1.05 : 1.35)) + "px -apple-system, 'Segoe UI', system-ui, sans-serif";
      g.textAlign = "center"; g.textBaseline = "middle";
      g.fillText(count, wide && !${badgeOnly} ? s - r * 1.3 : cx, cy + r * 0.08);
    }
    return c.toDataURL("image/png");
  })()`);
  return Buffer.from(url.split(",")[1], "base64");
};

app.on("window-all-closed", () => {});
app.whenReady().then(async () => {
  mkdirSync(out, { recursive: true });
  const w = new BrowserWindow({ show: false, width: 64, height: 64 });
  await w.loadURL("data:text/html,<body></body>");
  const save = (name, buf) => writeFileSync(join(out, name), buf);
  for (const [scale, suffix] of [[1, ""], [2, "@2x"]]) {
    save(`trayTemplate${suffix}.png`, await draw(w, svg("trayTemplate.svg"), 18 * scale, null, false));
    save(`tray${suffix}.png`, await draw(w, svg("icon.svg"), 16 * scale, null, false));
    for (const [i, n] of counts.entries()) {
      const name = n === "9+" ? "9plus" : n;
      save(`tray-${name}${suffix}.png`, await draw(w, svg("icon.svg"), 16 * scale, n, false));
      save(`overlay-${name}${suffix}.png`, await draw(w, null, 16 * scale, n, true));
    }
  }
  console.log(`wrote the tray icons to ${out}`);
  app.quit();
});
