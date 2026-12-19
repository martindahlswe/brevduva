import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createServer, type Server } from "node:http";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { checkLatest, detectInstall, download, install, isNewer, macSwapScript, pickAsset, sha256Of, type Asset, type Release } from "../src-tauri/notice/electron-update.ts";

const sha = (b: Buffer | string) => createHash("sha256").update(b).digest("hex");

function release(version: string, names: string[], extra: Partial<Release> = {}): Release {
  return {
    tag_name: `v${version}`, html_url: `https://github.com/martindahlswe/brevduva/releases/tag/v${version}`,
    assets: names.map((name) => ({ name, size: 3, browser_download_url: `http://x/${name}`, digest: `sha256:${sha("abc")}` })),
    ...extra,
  };
}

/** A stand-in for api.github.com and the download host. */
async function server(routes: Record<string, (res: import("node:http").ServerResponse) => void>): Promise<{ url: string; close: () => void }> {
  const s: Server = createServer((req, res) => {
    const route = routes[req.url ?? ""];
    if (route) route(res); else { res.statusCode = 404; res.end("{}"); }
  });
  await new Promise<void>((r) => s.listen(0, "127.0.0.1", r));
  const { port } = s.address() as { port: number };
  return { url: `http://127.0.0.1:${port}`, close: () => s.close() };
}
const json = (body: unknown) => (res: import("node:http").ServerResponse) => { res.setHeader("content-type", "application/json"); res.end(JSON.stringify(body)); };

test("compares versions, and never offers a pre-release", () => {
  assert.ok(isNewer("0.6.2", "0.6.1"));
  assert.ok(isNewer("v0.10.0", "0.9.9"));
  assert.ok(isNewer("1.0.0", "0.99.99"));
  assert.ok(!isNewer("0.6.1", "0.6.1"));
  assert.ok(!isNewer("0.6.0", "0.6.1"));
  assert.ok(!isNewer("0.7.0-beta.1", "0.6.1"));
  assert.ok(!isNewer("nightly", "0.6.1"));
});

test("picks this system's package from a release", () => {
  const r = release("0.7.0", ["Brevduva-0.7.0-arm64-mac.zip", "Brevduva-0.7.0-arm64.dmg", "Brevduva-0.7.0-x64-mac.zip", "Brevduva-0.7.0-x64-setup.exe", "Brevduva-0.7.0-x86_64.AppImage", "Brevduva-0.7.0-amd64.deb"]);
  assert.equal(pickAsset(r, { kind: "mac", app: "/Applications/Brevduva.app" }, "arm64")?.name, "Brevduva-0.7.0-arm64-mac.zip");
  assert.equal(pickAsset(r, { kind: "mac", app: "/Applications/Brevduva.app" }, "x64")?.name, "Brevduva-0.7.0-x64-mac.zip");
  assert.equal(pickAsset(r, { kind: "windows" }, "x64")?.name, "Brevduva-0.7.0-x64-setup.exe");
  assert.equal(pickAsset(r, { kind: "appimage", file: "/opt/Brevduva.AppImage" }, "x64")?.name, "Brevduva-0.7.0-x86_64.AppImage");
  assert.equal(pickAsset(r, { kind: "appimage", file: "/opt/Brevduva.AppImage" }, "arm64"), null);
  assert.equal(pickAsset(r, { kind: "manual", why: "deb" }, "x64"), null);
});

test("reads GitHub's digest of an asset", () => {
  const a: Asset = { name: "x", size: 1, browser_download_url: "", digest: `sha256:${"AB".repeat(32)}` };
  assert.equal(sha256Of(a), "ab".repeat(32));
  assert.equal(sha256Of({ ...a, digest: null }), null);
  assert.equal(sha256Of({ ...a, digest: "md5:abc" }), null);
});

test("knows which installs can update themselves", () => {
  assert.equal(detectInstall({ platform: "darwin", execPath: "/x/Brevduva.app/Contents/MacOS/Brevduva", packaged: false }).kind, "manual");
  const root = mkdtempSync(join(tmpdir(), "brevduva-inst-"));
  assert.deepEqual(detectInstall({ platform: "darwin", execPath: `${root}/Brevduva.app/Contents/MacOS/Brevduva`, packaged: true }), { kind: "mac", app: `${root}/Brevduva.app` });
  assert.equal(detectInstall({ platform: "darwin", execPath: "/private/var/folders/x/AppTranslocation/ABC/d/Brevduva.app/Contents/MacOS/Brevduva", packaged: true }).kind, "manual");
  assert.equal(detectInstall({ platform: "darwin", execPath: "/Volumes/Brevduva 0.6.1/Brevduva.app/Contents/MacOS/Brevduva", packaged: true }).kind, "manual");
  assert.equal(detectInstall({ platform: "win32", execPath: "C:\\x\\Brevduva.exe", packaged: true }).kind, "windows");
  assert.deepEqual(detectInstall({ platform: "linux", execPath: "/tmp/.mount_x/brevduva", packaged: true, appImage: `${root}/Brevduva.AppImage` }), { kind: "appimage", file: `${root}/Brevduva.AppImage` });
  assert.equal(detectInstall({ platform: "linux", execPath: "/opt/Brevduva/brevduva", packaged: true }).kind, "manual"); // the .deb
  if (process.getuid?.() !== 0) assert.equal(detectInstall({ platform: "linux", execPath: "/x", packaged: true, appImage: "/usr/bin/Brevduva.AppImage" }).kind, "manual");
});

test("asks GitHub for the latest release and finds the newer package", async () => {
  const latest = release("0.7.0", ["Brevduva-0.7.0-arm64-mac.zip"]);
  const s = await server({ "/repos/martindahlswe/brevduva/releases/latest": json(latest) });
  try {
    const mac = { kind: "mac", app: "/Applications/Brevduva.app" } as const;
    const r = await checkLatest({ current: "0.6.1", install: mac, arch: "arm64", api: s.url });
    assert.equal(r.version, "0.7.0");
    assert.ok(r.newer);
    assert.equal(r.asset?.name, "Brevduva-0.7.0-arm64-mac.zip");
    const same = await checkLatest({ current: "0.7.0", install: mac, arch: "arm64", api: s.url });
    assert.ok(!same.newer);
    assert.equal(same.asset, null);
    const other = await checkLatest({ current: "0.6.1", install: { kind: "windows" }, arch: "x64", api: s.url });
    assert.ok(other.newer);
    assert.equal(other.asset, null); // newer, but nothing for this system: the user is offered the release page
  } finally { s.close(); }
});

test("says so when there is no release, or GitHub fails", async () => {
  const s = await server({ "/repos/martindahlswe/brevduva/releases/latest": (res) => { res.statusCode = 502; res.end(); } });
  try { await assert.rejects(checkLatest({ current: "0.6.1", install: { kind: "windows" }, arch: "x64", api: s.url }), /502/); } finally { s.close(); }
  const none = await server({});
  try { await assert.rejects(checkLatest({ current: "0.6.1", install: { kind: "windows" }, arch: "x64", api: none.url }), /No release/); } finally { none.close(); }
  const draft = await server({ "/repos/martindahlswe/brevduva/releases/latest": json(release("9.0.0", [], { prerelease: true })) });
  try { await assert.rejects(checkLatest({ current: "0.6.1", install: { kind: "windows" }, arch: "x64", api: draft.url }), /pre-release/); } finally { draft.close(); }
});

test("downloads a package and checks it against its digest", async () => {
  const body = Buffer.from("the new version".repeat(1000));
  const s = await server({ "/pkg": (res) => res.end(body), "/redirect": (res) => { res.statusCode = 302; res.setHeader("location", "/pkg"); res.end(); } });
  try {
    const asset: Asset = { name: "Brevduva-0.7.0-arm64-mac.zip", size: body.length, browser_download_url: `${s.url}/redirect`, digest: `sha256:${sha(body)}` };
    let progress = 0;
    const file = await download(asset, { onProgress: (d) => { progress = d; } });
    assert.deepEqual(readFileSync(file), body);
    assert.equal(progress, body.length);
    assert.equal(statSync(file).mode & 0o777, 0o600);

    await assert.rejects(download({ ...asset, digest: `sha256:${sha("something else")}` }), /checksum/);
    await assert.rejects(download({ ...asset, digest: null }), /no checksum/);
    await assert.rejects(download({ ...asset, name: "../evil.zip" }), /Unexpected file name/);
    await assert.rejects(download({ ...asset, browser_download_url: `${s.url}/missing` }), /failed \(404\)/);
  } finally { s.close(); }
});

test("macOS: swaps the app bundle once the app has quit, and puts the old one back if that fails", { skip: process.platform === "win32" }, () => {
  const root = mkdtempSync(join(tmpdir(), "brevduva-swap-"));
  const app = join(root, "Applications", "Brevduva.app"), fresh = join(root, "tmp", "unpacked", "Brevduva.app");
  mkdirSync(app, { recursive: true }); writeFileSync(join(app, "version"), "old");
  mkdirSync(fresh, { recursive: true }); writeFileSync(join(fresh, "version"), "new");
  const run = (env: Record<string, string>) => execFileSync("/bin/sh", ["-c", macSwapScript()], { stdio: "pipe", env: { PATH: process.env.PATH!, BD_PID: "999999", BD_APP: app, BD_OLD: `${app}.old`, BD_RELAUNCH: "0", ...env } });
  run({ BD_NEW: fresh, BD_TMP: join(root, "tmp") });
  assert.equal(readFileSync(join(app, "version"), "utf8"), "new");
  assert.ok(!existsSync(`${app}.old`));
  assert.ok(!existsSync(join(root, "tmp")));
  // the new bundle has gone missing: the app stays as it was
  run({ BD_NEW: join(root, "nothing"), BD_TMP: join(root, "nothing") });
  assert.equal(readFileSync(join(app, "version"), "utf8"), "new");
});

test("Linux: an AppImage is replaced by the new one", { skip: process.platform === "win32" }, () => {
  const root = mkdtempSync(join(tmpdir(), "brevduva-appimage-"));
  const file = join(root, "Brevduva.AppImage"), downloaded = join(mkdtempSync(join(tmpdir(), "brevduva-update-")), "Brevduva-0.7.0-x86_64.AppImage");
  writeFileSync(file, "old"); writeFileSync(downloaded, "new");
  install({ kind: "appimage", file }, downloaded, "0.7.0", false);
  assert.equal(readFileSync(file, "utf8"), "new");
  assert.equal(statSync(file).mode & 0o777, 0o755);
  assert.throws(() => install({ kind: "manual", why: "deb" }, downloaded, "0.7.0", false), /cannot update itself/);
});
