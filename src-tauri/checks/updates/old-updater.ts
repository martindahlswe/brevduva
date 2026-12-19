// Electron Brevduva 0.11's own update code (src-tauri/notice/electron-update.ts, unchanged since 0.9.1), run on a copy of an install: it asks
// <api> (server.mjs) for the latest release, downloads this system's package, checks it and installs it once this quits,
// as the Electron app does when it quits.
//   node --experimental-strip-types old-updater.ts <install> http://127.0.0.1:<port> [--relaunch]
// <install>: macOS the copy of Brevduva.app, Linux the AppImage file, Windows the installed Brevduva.exe.
import { checkLatest, detectInstall, download, install } from "../../notice/electron-update.ts";
const [, , target, api] = process.argv;
const relaunch = process.argv.includes("--relaunch");
const inst = detectInstall({
  platform: process.platform, packaged: true,
  execPath: process.platform === "darwin" ? `${target}/Contents/MacOS/Brevduva` : target,
  appImage: process.platform === "linux" ? target : undefined,
});
console.log("install:", JSON.stringify(inst));
const r = await checkLatest({ current: "0.11.3", install: inst, arch: process.arch, api });
console.log("latest:", r.version, "newer:", r.newer, "asset:", r.asset?.name);
const file = await download(r.asset!);
console.log("downloaded and checked:", file);
install(inst, file, r.version, relaunch);
console.log(process.platform === "linux" ? "replaced" : "installing once this process has quit");
