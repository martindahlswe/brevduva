// The Linux packages (src-tauri/linux-packages.mjs): which ones each processor gets, their names in a release, and that
// the workflows build, install and expect exactly those.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { linuxBundles, linuxReleaseFiles } from "../../src-tauri/linux-packages.mjs";
import { ALL_SYSTEMS, LINUX_SYSTEMS } from "../ci-changes.mjs";

const read = (name: string) => readFileSync(new URL(`../../.github/workflows/${name}`, import.meta.url), "utf8");
const ARM = "ubuntu-22.04-arm";

test("x86-64 gets a .deb and an .rpm, 64-bit ARM a .deb; --bundles decides when given", () => {
  assert.equal(linuxBundles("x86_64-unknown-linux-gnu"), "deb,rpm");
  assert.equal(linuxBundles("aarch64-unknown-linux-gnu"), "deb");
  assert.equal(linuxBundles("aarch64-unknown-linux-gnu", "deb,rpm"), "deb,rpm");
  assert.equal(linuxBundles("x86_64-unknown-linux-gnu", "deb"), "deb");
});

test("a release's names and updater keys", () => {
  assert.deepEqual(linuxReleaseFiles("1.9.0", "x86_64", "deb,rpm"), [
    { bundle: "deb", name: "Brevduva-1.9.0-amd64.deb", key: "linux-x86_64-deb" },
    { bundle: "rpm", name: "Brevduva-1.9.0-x86_64.rpm", key: "linux-x86_64-rpm" },
  ]);
  assert.deepEqual(linuxReleaseFiles("1.9.0", "aarch64", "deb"), [
    { bundle: "deb", name: "Brevduva-1.9.0-arm64.deb", key: "linux-aarch64-deb" },
  ]);
});

test("release.yml expects each Linux package, its signature and its updater key, and no others", () => {
  const release = read("release.yml");
  const made = ["x86_64", "aarch64"].flatMap((arch) => linuxReleaseFiles("${v}", arch, linuxBundles(arch)));
  const listed = [...release.matchAll(/"(Brevduva-\$\{v\}-[^"]+\.(?:deb|rpm)(?:\.sig)?)"/g)].map((m) => m[1] ?? "");
  assert.deepEqual(listed.sort(), made.flatMap((f) => [f.name, `${f.name}.sig`]).sort());
  const required = release.match(/for key in (darwin-.*); do/)?.[1]?.split(" ").filter((k) => k.startsWith("linux-")) ?? [];
  assert.deepEqual(required.sort(), made.map((f) => f.key).sort());
  const refused = release.match(/for key in (linux-.*); do/)?.[1]?.split(" ") ?? [];
  for (const arch of ["x86_64", "aarch64"]) for (const k of [`linux-${arch}`, `linux-${arch}-appimage`]) assert.ok(refused.includes(k), k);
});

test("CI, the release and the warm-up build on the same systems, 64-bit ARM Linux among them", () => {
  assert.ok(LINUX_SYSTEMS.includes(ARM));
  for (const name of ["release.yml", "warm-cache.yml"]) {
    const os = read(name).match(/^\s+os: \[(.+)\]$/m)?.[1]?.split(", ") ?? [];
    assert.deepEqual(os.sort(), [...ALL_SYSTEMS].sort(), name);
  }
});

test("CI installs the ARM package on Debian 13 and starts it, and checks the licences of what it carries", () => {
  const ci = read("ci.yml");
  assert.match(ci, /\{ distro: "debian:13", runner: ubuntu-22\.04-arm, package: deb,/);
  assert.match(ci, /aarch64-unknown-linux-gnu.*notices\.mjs --check/);
});
