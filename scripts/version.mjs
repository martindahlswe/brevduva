// The version is in package.json; CHANGELOG.md must have a section for it before it is released.
//   node scripts/version.mjs 0.7.0              set it in package.json
//   node scripts/version.mjs --check            fail if CHANGELOG.md has no section and link for it (CI)
//   node scripts/version.mjs --check --tag v0.7.0   also fail if the release tag is another version
import { readFileSync, writeFileSync } from "node:fs";

const root = new URL("../", import.meta.url);
const read = (p) => readFileSync(new URL(p, root), "utf8");
const args = process.argv.slice(2);

if (args[0] === "--check") {
  const v = JSON.parse(read("package.json")).version;
  const log = read("CHANGELOG.md");
  const problems = [];
  if (args[1] === "--tag" && args[2]?.replace(/^v/, "") !== v) problems.push(`the tag ${args[2]} is not package.json's version ${v}`);
  const esc = v.replace(/\./g, "\\.");
  if (!new RegExp(`^## \\[${esc}\\] - \\d{4}-\\d{2}-\\d{2}$`, "m").test(log)) problems.push(`CHANGELOG.md has no "## [${v}] - <date>" section`);
  if (!new RegExp(`^\\[${esc}\\]: https://github\\.com/martindahlswe/brevduva/releases/tag/v${esc}$`, "m").test(log)) problems.push(`CHANGELOG.md has no link for [${v}]`);
  if (problems.length) { console.error(problems.map((p) => `- ${p}`).join("\n")); process.exit(1); }
  console.log(`Version ${v} (NCMail ${JSON.parse(read("ncmail/package.json")).version}).`);
} else {
  const v = args[0];
  if (!/^\d+\.\d+\.\d+$/.test(v ?? "")) { console.error("Usage: node scripts/version.mjs <major.minor.patch>"); process.exit(1); }
  writeFileSync(new URL("package.json", root), read("package.json").replace(/("version":\s*")[^"]+/, `$1${v}`));
  console.log(`Version set to ${v}. Add a section for it to CHANGELOG.md, then commit and tag v${v}.`);
}
