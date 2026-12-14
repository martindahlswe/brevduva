// Run by the real Electron (the version Brevduva 0.11 has): keeps a made-up key (or BD_KEY's) in <dir>/secret-key.enc with
// safeStorage, as src/main.ts does, for an app named Brevduva whose data folder is <dir>. The app's reader
// (src-tauri/src/safestorage.rs) then reads it back: BREVDUVA_SAFESTORAGE_FIXTURES=<parent of dir>
// cargo test -p brevduva the_real_electrons_blobs -- --ignored
//   electron write-key.cjs <dir> [--password-store=gnome-libsecret|basic]   (Linux: which keyring Chromium uses)
const { app, safeStorage } = require("electron");
const { writeFileSync } = require("node:fs");
const { join } = require("node:path");
const dir = process.argv.find((a, i) => i > 1 && !a.startsWith("-") && !a.endsWith(".cjs"));
app.setName("Brevduva");
app.setPath("userData", dir);
app.whenReady().then(async () => {
  const key = process.env.BD_KEY || require("node:crypto").randomBytes(32).toString("base64");
  const ok = await safeStorage.isAsyncEncryptionAvailable();
  if (ok) writeFileSync(join(dir, "secret-key.enc"), await safeStorage.encryptStringAsync(key));
  writeFileSync(join(dir, "expected.json"), JSON.stringify({ key, ok, backend: process.platform === "linux" ? safeStorage.getSelectedStorageBackend() : process.platform }));
  console.log(`wrote: available ${ok}, backend ${process.platform === "linux" ? safeStorage.getSelectedStorageBackend() : process.platform}`);
  app.quit();
});
