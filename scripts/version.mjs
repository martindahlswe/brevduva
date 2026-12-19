// The app's version is in package.json and, for every Rust crate, in Cargo.toml's [workspace.package] (and so in
// Cargo.lock). CHANGELOG.md must have a section for it before it is released.
//   node scripts/version.mjs 0.7.0              set it in package.json, Cargo.toml and Cargo.lock
//   node scripts/version.mjs --check            fail if those disagree, or CHANGELOG.md has no section and link for it (CI)
//   node scripts/version.mjs --check --tag v0.7.0   also fail if the release tag is another version
import { readFileSync, writeFileSync } from "node:fs";

const root = new URL("../", import.meta.url);
const read = (p) => readFileSync(new URL(p, root), "utf8");
const write = (p, s) => writeFileSync(new URL(p, root), s);
const args = process.argv.slice(2);

// [workspace.package]'s version line in Cargo.toml
const cargoVersion = /(\[workspace\.package\][^[]*?\nversion = ")([^"]+)(")/;
// a workspace crate's entry in Cargo.lock: a brevduva package with no source (it's in this repository)
const lockEntry = /(\[\[package\]\]\nname = "brevduva[a-z-]*"\nversion = ")([^"]+)("\n(?!source))/g;

if (args[0] === "--check") {
  const v = JSON.parse(read("package.json")).version;
  const log = read("CHANGELOG.md");
  const problems = [];
  if (args[1] === "--tag" && args[2]?.replace(/^v/, "") !== v) problems.push(`the tag ${args[2]} is not package.json's version ${v}`);
  const cargo = read("Cargo.toml").match(cargoVersion)?.[2];
  if (cargo !== v) problems.push(`Cargo.toml's workspace version ${cargo} is not package.json's version ${v}`);
  const shell = read("src-tauri/Cargo.toml");
  if (!/^version\.workspace = true$/m.test(shell)) problems.push("src-tauri/Cargo.toml must take the workspace's version (version.workspace = true)");
  const locked = [...read("Cargo.lock").matchAll(lockEntry)].map((m) => m[2]);
  if (!locked.length) problems.push("Cargo.lock has no brevduva crates");
  if (locked.some((l) => l !== v)) problems.push(`Cargo.lock has the crates at ${[...new Set(locked)].join(", ")}, not ${v} (cargo update --workspace)`);
  const esc = v.replace(/\./g, "\\.");
  if (!new RegExp(`^## \\[${esc}\\] - \\d{4}-\\d{2}-\\d{2}$`, "m").test(log)) problems.push(`CHANGELOG.md has no "## [${v}] - <date>" section`);
  if (!new RegExp(`^\\[${esc}\\]: https://github\\.com/martindahlswe/brevduva/releases/tag/v${esc}$`, "m").test(log)) problems.push(`CHANGELOG.md has no link for [${v}]`);
  if (problems.length) { console.error(problems.map((p) => `- ${p}`).join("\n")); process.exit(1); }
  console.log(`Version ${v}.`);
} else {
  const v = args[0];
  if (!/^\d+\.\d+\.\d+$/.test(v ?? "")) { console.error("Usage: node scripts/version.mjs <major.minor.patch>"); process.exit(1); }
  write("package.json", read("package.json").replace(/("version":\s*")[^"]+/, `$1${v}`));
  const cargo = read("Cargo.toml");
  if (!cargoVersion.test(cargo)) { console.error("Cargo.toml has no version in [workspace.package]"); process.exit(1); }
  write("Cargo.toml", cargo.replace(cargoVersion, `$1${v}$3`));
  write("Cargo.lock", read("Cargo.lock").replace(lockEntry, `$1${v}$3`));
  console.log(`Version set to ${v} (package.json, Cargo.toml, Cargo.lock). Add a section for it to CHANGELOG.md, then commit and tag v${v}.`);
}
