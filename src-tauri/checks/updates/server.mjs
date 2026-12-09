// A stand-in for GitHub on 127.0.0.1, for checking updates (docs/releasing-tauri.md): the releases API that Electron
// Brevduva 0.11 asks, latest.json that the Tauri app asks, and the files. <dir> holds files-<version>/ folders, each a
// copy of release/tauri/ from src-tauri/stage.mjs --release --version <version>.
//   node server.mjs <dir> <port> <version for 0.11> <version for latest.json>
import { createServer } from "node:http";
import { createHash } from "node:crypto";
import { createReadStream, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
const [, , dir, port, apiVersion, jsonVersion] = process.argv;
const base = `http://127.0.0.1:${port}`;
const file = (v, name) => join(dir, `files-${v}`, name);
createServer((req, res) => {
  console.log(req.method, req.url);
  if (req.url === "/repos/martindahlswe/brevduva/releases/latest") {
    const name = `Brevduva-${apiVersion}-arm64-mac.zip`, f = file(apiVersion, name);
    const digest = "sha256:" + createHash("sha256").update(readFileSync(f)).digest("hex");
    res.setHeader("content-type", "application/json");
    return res.end(JSON.stringify({ tag_name: `v${apiVersion}`, html_url: `${base}/release`, draft: false, prerelease: false,
      assets: [{ name, size: statSync(f).size, browser_download_url: `${base}/dl/${apiVersion}/${name}`, digest }] }));
  }
  if (req.url === "/latest.json") {
    const p = JSON.parse(readFileSync(file(jsonVersion, "latest-darwin-aarch64.json"), "utf8"));
    res.setHeader("content-type", "application/json");
    return res.end(JSON.stringify({ version: p.version, notes: "test", pub_date: new Date().toISOString(),
      platforms: { [p.target]: { signature: p.signature, url: `${base}/dl/${p.version}/${p.url.split("/").pop()}` } } }));
  }
  const m = /^\/dl\/([\d.]+)\/([\w.-]+)$/.exec(req.url);
  if (m) { res.setHeader("content-length", statSync(file(m[1], m[2])).size); return createReadStream(file(m[1], m[2])).pipe(res); }
  res.statusCode = 404; res.end();
}).listen(Number(port), "127.0.0.1", () => console.log(`serving on ${base}`));
