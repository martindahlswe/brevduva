// Points the Nix package (nix/package.nix) at a published release: its x86_64 AppImage and that file's SHA-256, as
// GitHub gives it. Run after publishing a release, and commit nix/source.json.
//   node scripts/nix-source.mjs v1.1.0
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";

const tag = process.argv[2];
if (!/^v\d+\.\d+\.\d+$/.test(tag ?? "")) { console.error("usage: node scripts/nix-source.mjs vX.Y.Z"); process.exit(2); }
const version = tag.slice(1);
const name = `Brevduva-${version}-x86_64.AppImage`;
const assets = JSON.parse(execFileSync("gh", ["api", `repos/martindahlswe/brevduva/releases/tags/${tag}`, "-q", ".assets"], { encoding: "utf8" }));
const asset = assets.find((a) => a.name === name);
if (!asset?.digest?.startsWith("sha256:")) { console.error(`${tag} has no ${name} with a SHA-256`); process.exit(1); }
const hash = `sha256-${Buffer.from(asset.digest.slice(7), "hex").toString("base64")}`;
const url = `https://github.com/martindahlswe/brevduva/releases/download/${tag}/${name}`;
writeFileSync(join(import.meta.dirname, "..", "nix", "source.json"), JSON.stringify({ version, url, hash }, null, 2) + "\n");
console.log(`nix/source.json: ${version} ${hash}`);
