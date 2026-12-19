// scripts/version.mjs on a small copy of the repository's version files: setting a version writes package.json,
// Cargo.toml and the workspace crates in Cargo.lock (never a crate from crates.io), and --check fails when they disagree.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const script = new URL("../scripts/version.mjs", import.meta.url).pathname;

const lock = (v: string, other = "1.2.3") => `version = 4

[[package]]
name = "brevduva"
version = "${v}"
dependencies = [
 "brevduva-core",
]

[[package]]
name = "brevduva-core"
version = "${v}"

[[package]]
name = "brevduva-lookalike"
version = "${other}"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "00"
`;

/** A folder with the files version.mjs reads, at version `v`; returns it and a way to run the script there. */
function repo(v: string, changelog = v) {
  const dir = mkdtempSync(join(tmpdir(), "brevduva-version-"));
  mkdirSync(join(dir, "scripts"));
  mkdirSync(join(dir, "src-tauri"));
  copyFileSync(script, join(dir, "scripts", "version.mjs"));
  writeFileSync(join(dir, "package.json"), `{\n  "name": "brevduva",\n  "version": "${v}",\n  "private": true\n}\n`);
  writeFileSync(join(dir, "Cargo.toml"), `[workspace]\nmembers = ["src-tauri"]\n\n[workspace.package]\n# the app's version\nversion = "${v}"\nedition = "2024"\n\n[workspace.dependencies]\nserde = { version = "1" }\n`);
  writeFileSync(join(dir, "src-tauri", "Cargo.toml"), `[package]\nname = "brevduva"\nversion.workspace = true\n`);
  writeFileSync(join(dir, "Cargo.lock"), lock(v));
  writeFileSync(join(dir, "CHANGELOG.md"), `# Changelog\n\n## [${changelog}] - 2026-12-19\n\n### Fixed\n\n- Something.\n\n[${changelog}]: https://github.com/martindahlswe/brevduva/releases/tag/v${changelog}\n`);
  const run = (...args: string[]) => spawnSync(process.execPath, [join(dir, "scripts", "version.mjs"), ...args], { encoding: "utf8" });
  const read = (f: string) => readFileSync(join(dir, f), "utf8");
  return { dir, run, read, write: (f: string, s: string) => writeFileSync(join(dir, f), s) };
}

test("--check passes when package.json, Cargo.toml, Cargo.lock and the changelog agree", () => {
  const r = repo("1.6.0").run("--check");
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /Version 1\.6\.0\./);
});

test("setting a version writes package.json, the workspace version and the workspace crates in Cargo.lock", () => {
  const { run, read } = repo("1.6.0");
  const r = run("1.6.1");
  assert.equal(r.status, 0, r.stderr);
  assert.equal(JSON.parse(read("package.json")).version, "1.6.1");
  assert.match(read("Cargo.toml"), /\[workspace\.package\]\n# the app's version\nversion = "1\.6\.1"/);
  assert.match(read("Cargo.toml"), /serde = \{ version = "1" \}/, "a dependency's version is left alone");
  assert.equal(read("Cargo.lock"), lock("1.6.1"), "only the workspace's crates change; a crates.io crate keeps its version");
});

test("setting the version back gives the same files", () => {
  const { run, read } = repo("1.6.0");
  const before = ["package.json", "Cargo.toml", "Cargo.lock"].map(read);
  run("1.7.0");
  run("1.6.0");
  assert.deepEqual(["package.json", "Cargo.toml", "Cargo.lock"].map(read), before);
});

test("--check fails when Cargo.toml has another version", () => {
  const { run, read, write } = repo("1.6.0");
  write("Cargo.toml", read("Cargo.toml").replace('version = "1.6.0"', 'version = "0.12.0-dev"'));
  const r = run("--check");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /Cargo\.toml's workspace version 0\.12\.0-dev is not package\.json's version 1\.6\.0/);
});

test("--check fails when a workspace crate in Cargo.lock has another version", () => {
  const { run, read, write } = repo("1.6.0");
  write("Cargo.lock", read("Cargo.lock").replace('name = "brevduva-core"\nversion = "1.6.0"', 'name = "brevduva-core"\nversion = "1.5.0"'));
  const r = run("--check");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /Cargo\.lock has the crates at 1\.6\.0, 1\.5\.0/);
});

test("--check fails when the shell has a version of its own", () => {
  const { run, write } = repo("1.6.0");
  write("src-tauri/Cargo.toml", `[package]\nname = "brevduva"\nversion = "1.6.0"\n`);
  const r = run("--check");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /src-tauri\/Cargo\.toml must take the workspace's version/);
});

test("--check fails without a changelog section, and with a tag for another version", () => {
  const r = repo("1.6.1", "1.6.0").run("--check", "--tag", "v1.6.2");
  assert.equal(r.status, 1);
  assert.match(r.stderr, /the tag v1\.6\.2 is not package\.json's version 1\.6\.1/);
  assert.match(r.stderr, /CHANGELOG\.md has no "## \[1\.6\.1\] - <date>" section/);
});

test("a version that isn't major.minor.patch is refused, and nothing is written", () => {
  const { run, read } = repo("1.6.0");
  const r = run("1.6");
  assert.equal(r.status, 1);
  assert.equal(JSON.parse(read("package.json")).version, "1.6.0");
});
