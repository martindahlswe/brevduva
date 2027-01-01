// Linux: a desktop finds a window's icon (Alt+Tab, the taskbar) by the window's name, which must be the menu entry's file
// name, in the same case. Tauri's packages call that file "<product name>.desktop"; the window gets the same name in
// main.rs. (src-tauri/checks/window-name.sh checks it with the packages installed, under X11 and Wayland.)
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const read = (path: string) => readFileSync(new URL(`../../${path}`, import.meta.url), "utf8");

test("the menu entry names the app's windows by the product name, as its own file is named", () => {
  const entry = read("src-tauri/linux/brevduva.desktop");
  assert.match(entry, /^StartupWMClass=\{\{name\}\}$/m);
  assert.match(entry, /^Name=\{\{name\}\}$/m);
});

test("the app takes that name before GTK starts", () => {
  const main = read("src-tauri/src/main.rs");
  const named = main.search(/context\.config\(\)\.product_name[^{]*\{\s*webkit2gtk::glib::set_prgname\(Some\(name\)\)/);
  assert.ok(named > 0, "main.rs gives the program the product name");
  assert.ok(named < main.indexOf("tauri::Builder::default()"), "before Tauri, and GTK with it, is set up");
});
