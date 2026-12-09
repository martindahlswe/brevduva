// Stages what the Tauri app bundle carries, next to the app's own binary (docs/rust-tauri-plan.md, Phase 1): the same
// resources/ the Electron build makes (web, service, postgres: scripts/build.mjs --stage), plus Node and the launcher
// that starts PostgreSQL and the service (legacy/backend.mjs). tauri.bundle.conf.json lists them for the bundle.
//   node src-tauri/stage.mjs            stage resources/ only
//   node src-tauri/stage.mjs --bundle   and build the app (macOS: target/release/bundle/macos/Brevduva Test.app)
// PostgreSQL isn't in tauri.bundle.conf.json: Tauri copies what a symlink points to, and the libraries are linked to
// each other (scripts/build.mjs dedupeLibraries), so it would be twice the size. It's copied in afterwards, links kept,
// and the app is signed again.
// Phase 1 later replaces the plain Node with a Node single-executable app, and Phase 2 drops Node and PostgreSQL.
import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, cpSync, mkdirSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..");
const res = join(root, "resources");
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

if (process.argv.includes("--bundle")) {
  if (process.platform !== "darwin") throw new Error("--bundle is for macOS so far");
  execFileSync("cargo", ["tauri", "build", "--bundles", "app", "--config", "tauri.bundle.conf.json"], { cwd: here, stdio: "inherit" });
  const conf = JSON.parse(execFileSync(process.execPath, ["-e", "process.stdout.write(require('fs').readFileSync(process.argv[1], 'utf8'))", join(here, "tauri.conf.json")], { encoding: "utf8" }));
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
}
