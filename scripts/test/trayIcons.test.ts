// scripts/tray-icons.mjs: the pictures it makes are the ones in assets/tray and the ones the app builds in
// (src-tauri/src/tray.rs), at the sizes it draws them; it looks for a Chromium browser where each system keeps one, and the
// drawing it hands the browser is a script that parses. (Drawing needs a browser, so it isn't run here.)
import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";

type Picture = { name: string; svg: string | null; size: number; count: string | null; badgeOnly: boolean };
const root = new URL("../../", import.meta.url);
const script = new URL("scripts/tray-icons.mjs", root).href;
const { pictures, browserCandidates, drawScript } = (await import(script)) as {
  pictures: () => Picture[];
  browserCandidates: (platform: string, env: Record<string, string | undefined>) => string[];
  drawScript: (p: { src: string | null; size: number; count: string | null; badgeOnly: boolean }) => string;
};

test("the script makes exactly the pictures in assets/tray, which are the ones the app builds in", () => {
  const made = pictures().map((p) => p.name).sort();
  assert.equal(made.length, 44);
  assert.equal(new Set(made).size, made.length);
  assert.deepEqual(readdirSync(new URL("assets/tray/", root)).filter((f) => f.endsWith(".png")).sort(), made);
  const tray = readFileSync(new URL("src-tauri/src/tray.rs", root), "utf8");
  const start = tray.indexOf("pictures!(");
  const list = tray.slice(start, tray.indexOf("\n);", start));
  assert.deepEqual([...list.matchAll(/"([^"]+\.png)"/g)].map((m) => m[1]).sort(), made);
});

test("each picture in assets/tray has the size the script draws it at", () => {
  for (const p of pictures()) {
    const png = readFileSync(new URL(`assets/tray/${p.name}`, root));
    // the IHDR chunk: width and height right after the signature and the chunk's length and type
    assert.deepEqual([png.readUInt32BE(16), png.readUInt32BE(20)], [p.size, p.size], p.name);
  }
  const by = Object.fromEntries(pictures().map((p) => [p.name, p]));
  assert.deepEqual(by["trayTemplate@2x.png"], { name: "trayTemplate@2x.png", svg: "trayTemplate.svg", size: 36, count: null, badgeOnly: false });
  assert.deepEqual(by["tray-9plus.png"], { name: "tray-9plus.png", svg: "icon.svg", size: 16, count: "9+", badgeOnly: false });
  assert.deepEqual(by["overlay-3@2x.png"], { name: "overlay-3@2x.png", svg: null, size: 32, count: "3", badgeOnly: true });
});

test("a browser is looked for where each system keeps one, the one BREVDUVA_CHROME names first", () => {
  const mac = browserCandidates("darwin", {});
  assert.equal(mac[0], "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
  assert.ok(mac.includes("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"));
  const win = browserCandidates("win32", { PROGRAMFILES: "C:\\Program Files" });
  assert.ok(win.some((p) => p.endsWith("chrome.exe")) && win.some((p) => p.endsWith("msedge.exe")), win.join(" "));
  const linux = browserCandidates("linux", {});
  assert.ok(linux.includes("/usr/bin/chromium") && linux.includes("/usr/bin/google-chrome"));
  assert.equal(browserCandidates("linux", { BREVDUVA_CHROME: "/opt/my/chrome" })[0], "/opt/my/chrome");
});

test("the drawing is a script that parses, with the picture's size and count in it", () => {
  for (const p of pictures()) {
    const js = drawScript({ ...p, src: p.svg && "data:image/svg+xml;base64,PHN2Zy8+" });
    assert.doesNotThrow(() => new Function(`return ${js}`), p.name);
    assert.ok(js.includes(`c.width = c.height = ${p.size};`), p.name);
    assert.ok(js.includes(`const count = ${JSON.stringify(p.count)};`), p.name);
  }
});
