// Stages what the Tauri app bundle carries, next to the app's own binary (docs/rust-tauri-plan.md, Phase 1): the same
// resources/ the Electron build makes (web, service, postgres: scripts/build.mjs --stage), plus Node and the launcher
// that starts PostgreSQL and the service (legacy/backend.mjs). tauri.bundle.conf.json lists them for the bundle.
//   node src-tauri/stage.mjs            stage resources/ only
//   node src-tauri/stage.mjs --bundle   and build the app (macOS: target/release/bundle/macos/Brevduva Test.app)
//   node src-tauri/stage.mjs --release [--version 0.12.0]
//       the real app (Brevduva.app, the Electron app's bundle ID, package.json's version unless given) and its release
//       files in release/tauri/ (docs/rust-tauri-plan.md, "Moving people over from Electron"):
//         Brevduva-<v>-<arch>-mac.zip          what Electron's Brevduva (0.11) downloads and swaps itself for
//         Brevduva-<v>-<arch>-mac.app.tar.gz   what this app's updater (updater.rs) downloads from 0.12 on, with its .sig
//         latest-darwin-<arch>.json            this system's entry for the release's latest.json (scripts/latest-json.mjs)
//       Needs the release key: its public half in src-tauri/updater.pub (or BREVDUVA_UPDATER_PUBKEY), and the private
//       key in TAURI_SIGNING_PRIVATE_KEY or TAURI_SIGNING_PRIVATE_KEY_PATH (with TAURI_SIGNING_PRIVATE_KEY_PASSWORD).
//   For checking the updates (docs/releasing-tauri.md): --bench builds with the checks' hooks, and --config <file> adds
//   a Tauri config of its own (an update server on http://127.0.0.1 needs dangerousInsecureTransportProtocol).
// PostgreSQL isn't in tauri.bundle.conf.json: Tauri copies what a symlink points to, and the libraries are linked to
// each other (scripts/build.mjs dedupeLibraries), so it would be twice the size. It's copied in afterwards, links kept,
// and the app is signed again.
// Phase 1 later replaces the plain Node with a Node single-executable app, and Phase 2 drops Node and PostgreSQL.
import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..");
const res = join(root, "resources");
const release = process.argv.includes("--release");
const arg = (name) => { const i = process.argv.indexOf(name); return i > 0 ? process.argv[i + 1] : undefined; };
const version = arg("--version") ?? JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version;
// the updater's key, built into the binary (updater.rs PUBKEY): without one the app updates nothing
const pubFile = join(here, "updater.pub");
const pubkey = process.env.BREVDUVA_UPDATER_PUBKEY || (existsSync(pubFile) ? readFileSync(pubFile, "utf8").trim() : "");
if (release && !pubkey) throw new Error("--release needs the release key's public half in src-tauri/updater.pub (see docs/releasing-tauri.md)");
if (release && !process.env.TAURI_SIGNING_PRIVATE_KEY && !process.env.TAURI_SIGNING_PRIVATE_KEY_PATH) throw new Error("--release needs TAURI_SIGNING_PRIVATE_KEY or TAURI_SIGNING_PRIVATE_KEY_PATH");
const run = (...args) => execFileSync(process.execPath, args, { cwd: root, stdio: "inherit" });

run(join(root, "scripts", "build.mjs"), "--stage"); // dist/ and resources/{web,service,postgres}
run(join(here, "legacy", "build.mjs")); // legacy/dist/backend.mjs

for (const d of ["node", "backend"]) rmSync(join(res, d), { recursive: true, force: true });
mkdirSync(join(res, "node"), { recursive: true });
mkdirSync(join(res, "backend"), { recursive: true });
const node = join(res, "node", process.platform === "win32" ? "node.exe" : "node");
copyFileSync(process.execPath, node); // the Node running this script
chmodSync(node, 0o755);
copyFileSync(join(here, "legacy", "dist", "backend.mjs"), join(res, "backend", "backend.mjs"));
console.log(`staged resources/ with Node ${process.version}`);

if (process.argv.includes("--bundle") || release) {
  if (process.platform !== "darwin") throw new Error("--bundle and --release are for macOS so far");
  // the test app has a name and bundle ID of its own, so it can sit beside the installed Brevduva; a release takes over
  // from the Electron app, so it has that one's (and the version)
  const overrides = release
    ? { productName: "Brevduva", identifier: "io.github.martindahlswe.brevduva", version }
    : { version };
  const extra = join(root, "target", "tauri.stage.conf.json");
  mkdirSync(dirname(extra), { recursive: true });
  writeFileSync(extra, JSON.stringify(overrides));
  const env = { ...process.env, BREVDUVA_UPDATER_PUBKEY: pubkey };
  if (!pubkey) delete env.BREVDUVA_UPDATER_PUBKEY;
  const more = [...(arg("--config") ? ["--config", arg("--config")] : []), ...(process.argv.includes("--bench") ? ["--features", "bench"] : [])];
  execFileSync("cargo", ["tauri", "build", "--bundles", "app", "--config", "tauri.bundle.conf.json", "--config", extra, ...more], { cwd: here, stdio: "inherit", env });
  const conf = { ...JSON.parse(readFileSync(join(here, "tauri.conf.json"), "utf8")), ...overrides };
  const app = join(root, "target", "release", "bundle", "macos", `${conf.productName}.app`);
  const pg = join(app, "Contents", "Resources", "postgres");
  rmSync(pg, { recursive: true, force: true });
  cpSync(join(res, "postgres"), pg, { recursive: true, verbatimSymlinks: true });
  // ad hoc, as the bundle was ("signingIdentity": "-"); a release is signed with the Developer ID instead
  execFileSync("codesign", ["--force", "--deep", "--sign", "-", app], { stdio: "inherit" });
  execFileSync("codesign", ["--verify", "--deep", "--strict", app], { stdio: "inherit" });
  // Tauri also copies the resources next to the release binary, which would make target/release/brevduva (the checks'
  // build) run as a bundled app on this snapshot instead of on the repository: they go
  for (const d of ["web", "service", "node", "backend", "postgres"]) rmSync(join(root, "target", "release", d), { recursive: true, force: true });
  console.log(`built ${app}`);
  if (release) releaseFiles(app);
}

/** The release files for this Mac (see the top). */
function releaseFiles(app) {
  const arch = process.arch; // as Electron names it (arm64, x64): 0.11's updater looks for that name
  const target = `darwin-${arch === "arm64" ? "aarch64" : "x86_64"}`;
  const out = join(root, "release", "tauri");
  rmSync(out, { recursive: true, force: true });
  mkdirSync(out, { recursive: true });
  const zip = join(out, `Brevduva-${version}-${arch}-mac.zip`);
  execFileSync("/usr/bin/ditto", ["-c", "-k", "--sequesterRsrc", "--keepParent", app, zip]);
  const tgz = join(out, `Brevduva-${version}-${arch}-mac.app.tar.gz`);
  // the .app at the top of the archive, as the updater plugin unpacks it; no AppleDouble files
  execFileSync("tar", ["-czf", tgz, "-C", dirname(app), "Brevduva.app"], { env: { ...process.env, COPYFILE_DISABLE: "1" } });
  // signed for this version: the app accepts it only for the version latest.json names (requireSignedVersion)
  execFileSync("cargo", ["tauri", "signer", "sign", "--app-version", version, tgz], { cwd: here, stdio: ["ignore", "ignore", "inherit"] });
  const signature = readFileSync(`${tgz}.sig`, "utf8").trim();
  const url = `https://github.com/martindahlswe/brevduva/releases/download/v${version}/${tgz.split("/").pop()}`;
  writeFileSync(join(out, `latest-${target}.json`), JSON.stringify({ version, target, url, signature }, null, 2) + "\n");
  console.log(`release files in ${out}`);
}
