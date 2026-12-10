// Stages what the Tauri app carries, next to the app's own binary (docs/rust-tauri-plan.md, Phase 1): the same
// resources/ the Electron build makes (web, service, postgres: scripts/build.mjs --stage), plus Node and the launcher
// that starts PostgreSQL and the service (legacy/backend.mjs). tauri.bundle.conf.json lists them for the bundle.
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
//   For checking: --bench builds with the checks' hooks; --config <file> adds a Tauri config of its own (an update
//   server on http://127.0.0.1 needs dangerousInsecureTransportProtocol); --prebuilt takes resources/web and
//   resources/service, and legacy/dist, as they are (built elsewhere) and only adds this system's PostgreSQL and Node.
// macOS: PostgreSQL isn't in the bundle's resources: Tauri copies what a symlink points to, and the libraries are linked
// to each other (scripts/build.mjs dedupeLibraries), so it would be twice the size. It's copied in afterwards, links kept,
// and the app is signed again. Windows has no links, and Linux packages get the copies.
// Phase 1 later replaces the plain Node with a Node single-executable app, and Phase 2 drops Node and PostgreSQL.
import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..");
const res = join(root, "resources");
const os = process.platform;
const release = process.argv.includes("--release");
const arg = (name) => { const i = process.argv.indexOf(name); return i > 0 ? process.argv[i + 1] : undefined; };
const version = arg("--version") ?? JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version;
// the updater's key, built into the binary (updater.rs PUBKEY): without one the app updates nothing
const pubFile = join(here, "updater.pub");
const pubkey = process.env.BREVDUVA_UPDATER_PUBKEY || (existsSync(pubFile) ? readFileSync(pubFile, "utf8").trim() : "");
if (release && !pubkey) throw new Error("--release needs the release key's public half in src-tauri/updater.pub (see docs/releasing-tauri.md)");
if (release && !process.env.TAURI_SIGNING_PRIVATE_KEY && !process.env.TAURI_SIGNING_PRIVATE_KEY_PATH) throw new Error("--release needs TAURI_SIGNING_PRIVATE_KEY or TAURI_SIGNING_PRIVATE_KEY_PATH");
const node = (...args) => execFileSync(process.execPath, args, { cwd: root, stdio: "inherit" });
// Tauri's command-line tool: `cargo tauri`, or another (BREVDUVA_TAURI, e.g. the npm package's where cargo can't build it)
const tauriCli = process.env.BREVDUVA_TAURI ? [process.env.BREVDUVA_TAURI] : ["cargo", "tauri"];
const tauri = (args, opts = {}) => execFileSync(tauriCli[0], [...tauriCli.slice(1), ...args], { cwd: here, stdio: "inherit", shell: os === "win32", ...opts });

if (process.argv.includes("--prebuilt")) {
  for (const d of ["web", "service"]) if (!existsSync(join(res, d))) throw new Error(`--prebuilt needs resources/${d}`);
  if (!existsSync(join(here, "legacy", "dist", "backend.mjs"))) throw new Error("--prebuilt needs legacy/dist/backend.mjs");
  if (!existsSync(join(res, "postgres"))) {
    // this system's PostgreSQL, as scripts/build.mjs --stage takes it (without the library links: see the top)
    const pkg = `@embedded-postgres/${os === "win32" ? "windows" : os}-${process.arch}`;
    const native = join(dirname(createRequire(join(root, "package.json")).resolve(pkg)), "..", "native");
    cpSync(native, join(res, "postgres"), { recursive: true, filter: (p) => !/[\\/](include|doc|man)([\\/]|$)/.test(p) && !p.endsWith("pg-symlinks.json") });
  }
} else {
  node(join(root, "scripts", "build.mjs"), "--stage"); // dist/ and resources/{web,service,postgres}
  node(join(here, "legacy", "build.mjs")); // legacy/dist/backend.mjs, src/notice.js
}

// Linux: without PostgreSQL's procedural languages (Python, Perl, Tcl), which Brevduva doesn't use: their libraries
// need the system's Python, Perl and Tcl, which the AppImage tool then looks for and stops without
if (os === "linux") {
  const pl = join(res, "postgres", "lib", "postgresql");
  if (existsSync(pl)) for (const f of readdirSync(pl)) if (/pl(python|perl|tcl)/.test(f)) rmSync(join(pl, f));
}
for (const d of ["node", "backend"]) rmSync(join(res, d), { recursive: true, force: true });
mkdirSync(join(res, "node"), { recursive: true });
mkdirSync(join(res, "backend"), { recursive: true });
const nodeBin = join(res, "node", os === "win32" ? "node.exe" : "node");
copyFileSync(process.execPath, nodeBin); // the Node running this script
chmodSync(nodeBin, 0o755);
copyFileSync(join(here, "legacy", "dist", "backend.mjs"), join(res, "backend", "backend.mjs"));
console.log(`staged resources/ with Node ${process.version}`);

if (process.argv.includes("--bundle") || release) {
  // the test app has a name and bundle ID of its own, so it can sit beside the installed Brevduva; a release takes over
  // from the Electron app, so it has that one's (and the version)
  const overrides = release ? { productName: "Brevduva", identifier: "io.github.martindahlswe.brevduva", version } : { version };
  // PostgreSQL among the resources where links don't matter (see the top)
  // Linux: the desktop file says the app opens mailto: links (and passes them on, %u), so it can be chosen for them.
  // Not on Windows, where the installer would then take every mailto: link for itself (main.rs make_default instead)
  if (os === "linux") overrides.plugins = { "deep-link": { desktop: { schemes: ["mailto"] } } };
  // Windows: the app's own brevduva: links, which a click on its notifications opens (notify.rs); the installer
  // registers them, and the uninstaller removes them
  if (os === "win32") overrides.plugins = { "deep-link": { desktop: { schemes: ["brevduva"] } } };
  if (os !== "darwin") overrides.bundle = { resources: { "../resources/web": "web", "../resources/service": "service", "../resources/node": "node", "../resources/backend": "backend", "../resources/postgres": "postgres" } };
  const extra = join(root, "target", "tauri.stage.conf.json");
  mkdirSync(dirname(extra), { recursive: true });
  writeFileSync(extra, JSON.stringify(overrides));
  const env = { ...process.env, BREVDUVA_UPDATER_PUBKEY: pubkey };
  if (!pubkey) delete env.BREVDUVA_UPDATER_PUBKEY;
  // the AppImage tool follows every library's links, and PostgreSQL's modules (lib/postgresql) find libpq and the other
  // libraries beside them only when PostgreSQL loads them: it's shown where they are
  if (os === "linux") env.LD_LIBRARY_PATH = [join(res, "postgres", "lib"), process.env.LD_LIBRARY_PATH].filter(Boolean).join(":");
  const bundles = os === "darwin" ? "app" : os === "win32" ? "nsis" : "appimage,deb";
  // Tauri adds to what an earlier build left (the bundles' folders, such as the AppImage's AppDir, and its copy of the
  // resources next to the binary, which it packs from): each build starts from nothing
  for (const b of [...bundles.split(","), "appimage_deb"]) rmSync(join(root, "target", "release", "bundle", b === "app" ? "macos" : b), { recursive: true, force: true });
  for (const d of ["web", "service", "node", "backend", "postgres"]) rmSync(join(root, "target", "release", d), { recursive: true, force: true });
  const more = [...(arg("--config") ? ["--config", arg("--config")] : []), ...(process.argv.includes("--bench") ? ["--features", "bench"] : [])];
  tauri(["build", "--bundles", bundles, "--config", "tauri.bundle.conf.json", "--config", extra, ...more], { env });
  const productName = overrides.productName ?? JSON.parse(readFileSync(join(here, "tauri.conf.json"), "utf8")).productName;
  const bundleDir = join(root, "target", "release", "bundle");
  let built;
  if (os === "darwin") {
    built = join(bundleDir, "macos", `${productName}.app`);
    const pg = join(built, "Contents", "Resources", "postgres");
    rmSync(pg, { recursive: true, force: true });
    cpSync(join(res, "postgres"), pg, { recursive: true, verbatimSymlinks: true });
    // ad hoc, as the bundle was ("signingIdentity": "-"); a release is signed with the Developer ID instead
    execFileSync("codesign", ["--force", "--deep", "--sign", "-", built], { stdio: "inherit" });
    execFileSync("codesign", ["--verify", "--deep", "--strict", built], { stdio: "inherit" });
  }
  // Tauri also copies the resources next to the release binary, which would make target/release/brevduva (the checks'
  // build) run as a bundled app on this snapshot instead of on the repository: they go
  for (const d of ["web", "service", "node", "backend", "postgres"]) rmSync(join(root, "target", "release", d), { recursive: true, force: true });
  console.log(`built ${built ?? bundleDir}`);
  if (release) releaseFiles(bundleDir, productName);
}

/** The release files for this system (see the top). */
function releaseFiles(bundleDir, productName) {
  const out = join(root, "release", "tauri");
  rmSync(out, { recursive: true, force: true });
  mkdirSync(out, { recursive: true });
  // the architecture as Electron's names have it (0.11's updater looks for them), and as the updater plugin's
  const electronArch = process.arch;
  const arch = { x64: "x86_64", arm64: "aarch64" }[process.arch] ?? process.arch;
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
    // for a first install, as the Electron releases had: made here, as Tauri's own would lack PostgreSQL (see the top)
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
    const deb = join(out, `Brevduva-${version}-${arch === "x86_64" ? "amd64" : "arm64"}.deb`);
    copyFileSync(one(join(bundleDir, "deb"), ".deb"), deb);
    offer(deb, `linux-${arch}-deb`);
  }
  const target = `${os === "win32" ? "windows" : os}-${arch}`;
  writeFileSync(join(out, `latest-${target}.json`), JSON.stringify({ version, platforms: entries }, null, 2) + "\n");
  console.log(`release files in ${out}`);
}
