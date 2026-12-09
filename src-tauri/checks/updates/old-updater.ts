// Electron Brevduva 0.11.3's own update code (src/update.ts, unchanged since 0.9.1), run on a copy of the installed app:
// it asks <api> (server.mjs) for the latest release, downloads the Mac zip, checks it and swaps the app once this quits.
//   node --experimental-strip-types old-updater.ts <copy of Brevduva.app> http://127.0.0.1:<port>
import { checkLatest, detectInstall, download, install } from "../../../src/update.ts";
const [, , app, api] = process.argv;
const inst = detectInstall({ platform: "darwin", execPath: `${app}/Contents/MacOS/Brevduva`, packaged: true });
console.log("install:", JSON.stringify(inst));
const r = await checkLatest({ current: "0.11.3", install: inst, arch: "arm64", api });
console.log("latest:", r.version, "newer:", r.newer, "asset:", r.asset?.name);
const file = await download(r.asset!);
console.log("downloaded and checked:", file);
install(inst, file, r.version, false);
console.log("swapping once this process has quit");
