// Where the build scripts look for a build (src-tauri/checks/build-dir.mjs): CI bundles and tests one ci-profile build,
// and stage.mjs, the start checks and the package check must all find it there; a release is only ever release.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { appBinary, buildDir, cargoProfile, profileFolder } from "../../src-tauri/checks/build-dir.mjs";

const repo = resolve(new URL("../..", import.meta.url).pathname);

test("the profile: asked for, else BREVDUVA_PROFILE, else release", () => {
  assert.equal(cargoProfile(undefined, {}), "release");
  assert.equal(cargoProfile(undefined, { BREVDUVA_PROFILE: "" }), "release");
  assert.equal(cargoProfile(undefined, { BREVDUVA_PROFILE: "ci" }), "ci");
  assert.equal(cargoProfile("dev", { BREVDUVA_PROFILE: "ci" }), "dev");
});

test("a profile name that isn't Cargo's is refused (it becomes a folder)", () => {
  for (const bad of ["../release", "ci/x", "", "a b"]) assert.throws(() => cargoProfile(bad, {}), /not a Cargo profile name/);
});

test("each profile's folder as Cargo names it", () => {
  assert.equal(profileFolder("release"), "release");
  assert.equal(profileFolder("ci"), "ci");
  assert.equal(profileFolder("dev"), "debug");
  assert.equal(profileFolder("test"), "debug");
  assert.equal(profileFolder("bench"), "release");
});

test("the build folder: target/ or CARGO_TARGET_DIR, the cross-build's triple, the profile's folder", () => {
  assert.equal(buildDir({ root: "/repo", env: {} }), join("/repo", "target", "release"));
  assert.equal(buildDir({ root: "/repo", env: { BREVDUVA_PROFILE: "ci" } }), join("/repo", "target", "ci"));
  assert.equal(buildDir({ root: "/repo", profile: "ci", target: "aarch64-apple-darwin", env: {} }), join("/repo", "target", "aarch64-apple-darwin", "ci"));
  assert.equal(buildDir({ root: "/repo", env: { CARGO_TARGET_DIR: "/cache/t", BREVDUVA_PROFILE: "ci" } }), join(resolve("/cache/t"), "ci"));
});

test("the app's binary, with .exe on Windows", () => {
  assert.equal(appBinary({ root: "/repo", env: { BREVDUVA_PROFILE: "ci" }, platform: "linux" }), join("/repo", "target", "ci", "brevduva"));
  assert.equal(appBinary({ root: "/repo", env: {}, platform: "win32" }), join("/repo", "target", "release", "brevduva.exe"));
});

test("stage.mjs --release refuses any profile but release, before building anything", () => {
  const r = spawnSync(process.execPath, [join(repo, "src-tauri", "stage.mjs"), "--release", "--profile", "ci"], { encoding: "utf8", env: { ...process.env, BREVDUVA_PROFILE: "" } });
  assert.notEqual(r.status, 0);
  assert.match(r.stderr, /--release builds with the release profile, not ci/);
});

test("the package check looks in the profile's folder", { skip: process.platform === "win32" && "needs bash" }, () => {
  const target = mkdtempSync(join(tmpdir(), "brevduva-build-dir-"));
  const r = spawnSync("bash", [join(repo, "src-tauri", "checks", "bundle-contents.sh")], { encoding: "utf8", env: { ...process.env, CARGO_TARGET_DIR: target, BREVDUVA_PROFILE: "ci" } });
  assert.notEqual(r.status, 0);
  assert.match(r.stdout, new RegExp(`no packages in ${target.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}/ci/bundle`));
});
