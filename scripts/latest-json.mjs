// Puts the release's latest.json together, for the Tauri app's updater (src-tauri/src/updater.rs): one entry per
// system, from the latest-<target>.json each package job writes (src-tauri/stage.mjs --release), and the version's
// release notes from CHANGELOG.md.
//   node scripts/latest-json.mjs <folder with latest-*.json> > latest.json
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

const dir = process.argv[2];
if (!dir) throw new Error("usage: node scripts/latest-json.mjs <folder>");
const parts = readdirSync(dir).filter((f) => /^latest-.+\.json$/.test(f)).map((f) => JSON.parse(readFileSync(join(dir, f), "utf8")));
if (!parts.length) throw new Error(`no latest-*.json in ${dir}`);
const versions = new Set(parts.map((p) => p.version));
if (versions.size !== 1) throw new Error(`the systems' files are for different versions: ${[...versions].join(", ")}`);
const [version] = versions;
const changelog = readFileSync(new URL("../CHANGELOG.md", import.meta.url), "utf8");
const at = changelog.indexOf(`## [${version}]`);
const notes = at < 0 ? "" : changelog.slice(changelog.indexOf("\n", at) + 1).split(/\n## /)[0].trim();
const platforms = Object.fromEntries(parts.map((p) => [p.target, { signature: p.signature, url: p.url }]));
process.stdout.write(JSON.stringify({ version, notes, pub_date: new Date().toISOString(), platforms }, null, 2) + "\n");
