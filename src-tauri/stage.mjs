// Stages what the Tauri app carries, next to the app's own binary: the web build (ui/dist) and its third-party notices.
// The core runs inside the app on SQLite, so there is no Node, no NCMail service and (from 1.3) no PostgreSQL: a 0.x data
// folder is moved by 1.2.x, and 1.3 points to it. tauri.bundle.conf.json lists the resources for the bundle.
//   node src-tauri/stage.mjs            stage resources/ only
//   node src-tauri/stage.mjs --bundle   and build the test app (macOS: target/release/bundle/macos/Brevduva Test.app;
//                                       Windows: an NSIS installer; Linux: an AppImage and a .deb), named so it can sit
//                                       beside the installed Brevduva
//   node src-tauri/stage.mjs --release [--version 0.12.0]
//       the real app (the Electron app's name and bundle ID, package.json's version unless given) and its release files
//       in release/tauri/ (docs/releasing-tauri.md):
//         macOS    Brevduva-<v>-<arch>-mac.zip              what Electron's Brevduva (0.11) downloads and swaps itself for
//                  Brevduva-<v>-<arch>-mac.dmg              for a first install
//                  Brevduva-<v>-<arch>-mac.app.tar.gz(.sig) what this app's updater (updater.rs) takes from 0.12 on
//         Windows  Brevduva-<v>-<arch>-setup.exe(.sig)      both: 0.11 runs it silently, and so does the plugin; it takes
//                                                           over the Electron install (windows/hooks.nsh)
//         Linux    Brevduva-<v>-<arch>.AppImage(.sig)       both: each replaces the AppImage it runs from
//                  Brevduva-<v>-<arch>.deb(.sig)            0.11 links to it; the plugin installs it (with pkexec)
//         and latest-<target>.json: this system's entries for the release's latest.json (scripts/latest-json.mjs)
//       Needs the release key: its public half in src-tauri/updater.pub (or BREVDUVA_UPDATER_PUBKEY), and the private
//       key in TAURI_SIGNING_PRIVATE_KEY or TAURI_SIGNING_PRIVATE_KEY_PATH (with TAURI_SIGNING_PRIVATE_KEY_PASSWORD).
//   --target <rust triple>  build for that system (cross-building; default: this one, or CARGO_BUILD_TARGET): the
//       notices list what that system's build carries, and Tauri builds into target/<triple>/release
//   For checking: --bench builds with the checks' hooks; --config <file> adds a Tauri config of its own (an update
//   server on http://127.0.0.1 needs dangerousInsecureTransportProtocol); --prebuilt takes resources/web as it
//   is (built elsewhere); --bundles appimage leaves out the .deb on Linux (Tauri downloads a GStreamer plugin for it,
//   which an offline check can do without).
import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..");
const res = join(root, "resources");
const os = process.platform;
const release = process.argv.includes("--release");
const arg = (name) => { const i = process.argv.indexOf(name); return i > 0 ? process.argv[i + 1] : undefined; };
const version = arg("--version") ?? JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version;
// the system the build is for: cross-built (--target, or CARGO_BUILD_TARGET for cargo itself) into target/<triple>/,
// or this one's, into target/release
const crossTarget = arg("--target") ?? process.env.CARGO_BUILD_TARGET;
const buildTarget = crossTarget ?? execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (.+)$/m)[1];
const releaseDir = join(root, "target", ...(crossTarget ? [crossTarget] : []), "release");
const tauriConf = JSON.parse(readFileSync(join(here, "tauri.conf.json"), "utf8"));
// the updater's key, built into the binary (updater.rs PUBKEY): without one the app updates nothing
const pubFile = join(here, "updater.pub");
const pubkey = process.env.BREVDUVA_UPDATER_PUBKEY || (existsSync(pubFile) ? readFileSync(pubFile, "utf8").trim() : "");
if (release && !pubkey) throw new Error("--release needs the release key's public half in src-tauri/updater.pub (see docs/releasing-tauri.md)");
if (release && !process.env.TAURI_SIGNING_PRIVATE_KEY && !process.env.TAURI_SIGNING_PRIVATE_KEY_PATH) throw new Error("--release needs TAURI_SIGNING_PRIVATE_KEY or TAURI_SIGNING_PRIVATE_KEY_PATH");
// Tauri's command-line tool: `cargo tauri`, or another (BREVDUVA_TAURI, e.g. the npm package's where cargo can't build it)
const tauriCli = process.env.BREVDUVA_TAURI ? [process.env.BREVDUVA_TAURI] : ["cargo", "tauri"];
const tauri = (args, opts = {}) => execFileSync(tauriCli[0], [...tauriCli.slice(1), ...args], { cwd: here, stdio: "inherit", shell: os === "win32", ...opts });

// what older versions carried, left by an earlier staging: Node, its launcher and NCMail's service (0.12), PostgreSQL (1.2)
for (const d of ["node", "backend", "service", "postgres"]) rmSync(join(res, d), { recursive: true, force: true });
const prebuilt = process.argv.includes("--prebuilt");
if (prebuilt) {
  if (!existsSync(join(res, "web", "index.html"))) throw new Error("--prebuilt needs resources/web");
} else {
  const web = join(root, "ui", "dist");
  if (!existsSync(join(web, "index.html"))) throw new Error("The web app is not built: run pnpm --filter @brevduva/ui build");
  rmSync(join(res, "web"), { recursive: true, force: true });
  cpSync(web, join(res, "web"), { recursive: true, filter: (p) => !p.endsWith(".map") });
}
// the third-party code in the target system's package and the license texts it asks for, beside the web app, so
// Help > Open-source licences can show it, and in every package. Linux: the AppImage's own as well, with the Ubuntu
// libraries only it carries; the AppImage has it in place of this one (below), the .deb and .rpm don't
const appimageNotices = join(root, "target", "THIRD-PARTY-NOTICES-APPIMAGE.txt");
const linux = buildTarget.includes("linux");
if (linux) mkdirSync(dirname(appimageNotices), { recursive: true });
execFileSync(process.execPath, [join(root, "scripts", "notices.mjs"), "--out", join(res, "web", "THIRD-PARTY-NOTICES.txt"), "--target", buildTarget,
  ...(linux ? ["--appimage-out", appimageNotices] : [])], { stdio: "inherit" });
console.log("staged resources/ (web, notices)");

if (process.argv.includes("--bundle") || release) {
  // the test app has a name and bundle ID of its own, so it can sit beside the installed Brevduva; a release takes over
  // from the Electron app, so it has that one's (and the version)
  const overrides = release ? { productName: "Brevduva", identifier: "io.github.martindahlswe.brevduva", version } : { version };
  // Linux: the desktop file says the app opens mailto: links (and passes them on, %u), so it can be chosen for them.
  // Not on Windows, where the installer would then take every mailto: link for itself (main.rs make_default instead)
  if (os === "linux") overrides.plugins = { "deep-link": { desktop: { schemes: ["mailto"] } } };
  // Linux: the AppImage's notices go over the package one in its copy of the resources (Tauri copies the resources to
  // usr/lib/<product name>/ first and these files after); scripts/notices-appimage.mjs checks they did
  const productName = overrides.productName ?? tauriConf.productName;
  if (linux) overrides.bundle = { linux: { appimage: { files: { [`/usr/lib/${productName}/web/THIRD-PARTY-NOTICES.txt`]: appimageNotices } } } };
  // Windows: the app's own brevduva: links, which a click on its notifications opens (notify.rs); the installer
  // registers them, and the uninstaller removes them
  if (os === "win32") overrides.plugins = { "deep-link": { desktop: { schemes: ["brevduva"] } } };
  const extra = join(root, "target", "tauri.stage.conf.json");
  mkdirSync(dirname(extra), { recursive: true });
  writeFileSync(extra, JSON.stringify(overrides));
  const env = { ...process.env, BREVDUVA_UPDATER_PUBKEY: pubkey };
  if (!pubkey) delete env.BREVDUVA_UPDATER_PUBKEY;
  const bundles = os === "darwin" ? "app" : os === "win32" ? "nsis" : (arg("--bundles") ?? "appimage,deb,rpm");
  // Tauri adds to what an earlier build left (the bundles' folders, such as the AppImage's AppDir, and its copy of the
  // resources next to the binary, which it packs from): each build starts from nothing
  for (const b of [...bundles.split(","), "appimage_deb"]) rmSync(join(releaseDir, "bundle", b === "app" ? "macos" : b), { recursive: true, force: true });
  for (const d of ["web", "service", "node", "backend", "postgres"]) rmSync(join(releaseDir, d), { recursive: true, force: true });
  const more = [...(arg("--config") ? ["--config", arg("--config")] : []), ...(process.argv.includes("--bench") ? ["--features", "bench"] : []),
    ...(arg("--target") ? ["--target", arg("--target")] : [])];
  tauri(["build", "--bundles", bundles, "--config", "tauri.bundle.conf.json", "--config", extra, ...more], { env });
  const bundleDir = join(releaseDir, "bundle");
  let built;
  if (os === "darwin") {
    built = join(bundleDir, "macos", `${productName}.app`);
    // Tauri signs it ad hoc ("signingIdentity": "-"): nothing is added afterwards, so the signature holds as it is
    execFileSync("codesign", ["--verify", "--deep", "--strict", built], { stdio: "inherit" });
  }
  // Tauri also copies the resources next to the release binary, which would make target/release/brevduva (the checks'
  // build) run as a bundled app on this snapshot instead of on the repository: they go
  for (const d of ["web", "service", "node", "backend", "postgres"]) rmSync(join(releaseDir, d), { recursive: true, force: true });
  console.log(`built ${built ?? bundleDir}`);
  if (release) releaseFiles(bundleDir, productName);
}

/** The release files for this system (see the top). */
function releaseFiles(bundleDir, productName) {
  const out = join(root, "release", "tauri");
  rmSync(out, { recursive: true, force: true });
  mkdirSync(out, { recursive: true });
  // the architecture (the target's) as the updater plugin's names have it, and as Electron's (0.11's updater looks for them)
  const arch = buildTarget.split("-")[0];
  const electronArch = { x86_64: "x64", aarch64: "arm64" }[arch] ?? arch;
  const entries = {};
  /** Signs a file for this version (requireSignedVersion: the app takes it only as that version) and names it in latest.json. */
  const offer = (file, ...targets) => {
    tauri(["signer", "sign", "--app-version", version, file], { stdio: ["ignore", "ignore", "inherit"] });
    const signature = readFileSync(`${file}.sig`, "utf8").trim();
    const url = `https://github.com/martindahlswe/brevduva/releases/download/v${version}/${basename(file)}`;
    for (const t of targets) entries[t] = { url, signature };
  };
  const one = (dir, ext) => {
    const found = readdirSync(dir).filter((f) => f.endsWith(ext) && f.includes(version));
    if (found.length !== 1) throw new Error(`expected one ${ext} for ${version} in ${dir}, found ${found.join(", ") || "none"}`);
    return join(dir, found[0]);
  };
  if (os === "darwin") {
    const app = join(bundleDir, "macos", `${productName}.app`);
    execFileSync("/usr/bin/ditto", ["-c", "-k", "--sequesterRsrc", "--keepParent", app, join(out, `Brevduva-${version}-${electronArch}-mac.zip`)]);
    const tgz = join(out, `Brevduva-${version}-${electronArch}-mac.app.tar.gz`);
    // the .app at the top of the archive, as the updater plugin unpacks it; no AppleDouble files
    execFileSync("tar", ["-czf", tgz, "-C", dirname(app), basename(app)], { env: { ...process.env, COPYFILE_DISABLE: "1" } });
    offer(tgz, `darwin-${arch}-app`, `darwin-${arch}`);
    // for a first install, as the Electron releases had, with the same name and layout as before (Applications beside it)
    const dmg = join(out, `Brevduva-${version}-${electronArch}-mac.dmg`);
    const folder = join(root, "target", "dmg");
    rmSync(folder, { recursive: true, force: true });
    mkdirSync(folder, { recursive: true });
    execFileSync("/usr/bin/ditto", [app, join(folder, basename(app))]);
    symlinkSync("/Applications", join(folder, "Applications"));
    execFileSync("hdiutil", ["create", "-quiet", "-volname", productName, "-srcfolder", folder, "-ov", "-format", "UDZO", dmg]);
    rmSync(folder, { recursive: true, force: true });
  } else if (os === "win32") {
    const exe = join(out, `Brevduva-${version}-${electronArch}-setup.exe`);
    copyFileSync(one(join(bundleDir, "nsis"), "-setup.exe"), exe);
    offer(exe, `windows-${arch}-nsis`, `windows-${arch}`);
  } else {
    // electron-builder's names: x86_64 for an AppImage, amd64 for a .deb
    const image = join(out, `Brevduva-${version}-${arch === "aarch64" ? "arm64" : arch}.AppImage`);
    copyFileSync(one(join(bundleDir, "appimage"), ".AppImage"), image);
    chmodSync(image, 0o755);
    offer(image, `linux-${arch}-appimage`, `linux-${arch}`);
    const asked = arg("--bundles") ?? "deb,rpm";
    if (asked.includes("deb")) {
      const deb = join(out, `Brevduva-${version}-${arch === "x86_64" ? "amd64" : "arm64"}.deb`);
      copyFileSync(one(join(bundleDir, "deb"), ".deb"), deb);
      offer(deb, `linux-${arch}-deb`);
    }
    // Fedora and the other RPM systems; the updater installs the next one with rpm -U, as it does a .deb with dpkg
    if (asked.includes("rpm")) {
      const rpm = join(out, `Brevduva-${version}-${arch}.rpm`);
      copyFileSync(one(join(bundleDir, "rpm"), ".rpm"), rpm);
      offer(rpm, `linux-${arch}-rpm`);
    }
  }
  const target = `${os === "win32" ? "windows" : os}-${arch}`;
  writeFileSync(join(out, `latest-${target}.json`), JSON.stringify({ version, platforms: entries }, null, 2) + "\n");
  console.log(`release files in ${out}`);
}
