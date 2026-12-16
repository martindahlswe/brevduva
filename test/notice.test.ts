import { test } from "node:test";
import assert from "node:assert/strict";
import { changelogSection, changesUrl, highlights, justUpdated, manualDownload, noticeFor, noticeKey, previousVersion, type UpdateState } from "../src/notice.ts";
import { noticeContent } from "../src/noticeview.ts";
import type { Release } from "../src/update.ts";

const release: Release = {
  tag_name: "v1.2.0", html_url: "https://github.com/martindahlswe/brevduva/releases/tag/v1.2.0",
  assets: ["Brevduva-1.2.0-amd64.deb", "Brevduva-1.2.0-arm64-mac.dmg", "Brevduva-1.2.0-arm64-mac.zip", "Brevduva-1.2.0-x64-setup.exe"]
    .map((name) => ({ name, size: 1, browser_download_url: `https://github.com/martindahlswe/brevduva/releases/download/v1.2.0/${name}` })),
};
const idle: UpdateState = { kind: "idle" };
const available: UpdateState = { kind: "available", version: "1.2.0", release };
const ready: UpdateState = { kind: "ready", version: "1.2.0", file: "/tmp/x.zip" };
const none = new Set<string>();
const updated = { version: "1.1.0", highlights: ["Something new"] };

test("each update state has its notice, with the words and buttons asked for", () => {
  const a = noticeFor(available, { current: "1.1.0", updated: null, dismissed: none })!;
  assert.deepEqual(a, { kind: "available", version: "1.2.0", current: "1.1.0" });
  const ac = noticeContent(a);
  assert.equal(`${ac.title} ${ac.text}`, "Brevduva 1.2.0 is available. You have 1.1.0.");
  assert.deepEqual(ac.buttons.map((b) => b.label), ["Download", "Release notes", "Later"]);
  assert.equal(ac.pill, "Update to 1.2.0"); // the button in the page's header

  const r = noticeFor(ready, { current: "1.1.0", updated: null, dismissed: none })!;
  const rc = noticeContent(r);
  assert.equal(`${rc.title} ${rc.text}`, "Brevduva 1.2.0 is ready. Restart to update, or it installs when you quit.");
  assert.deepEqual(rc.buttons.map((b) => b.label), ["Restart now", "Later"]);
  assert.equal(rc.pill, "Restart to update");

  const u = noticeFor(idle, { current: "1.1.0", updated, dismissed: none })!;
  const uc = noticeContent(u);
  assert.equal(uc.title, "Updated to 1.1.0");
  assert.deepEqual(uc.list, ["Something new"]);
  assert.deepEqual(uc.buttons.map((b) => b.label), ["All changes"]);
  assert.equal(uc.dismiss, "close");
  assert.equal(uc.pill, "What's new in 1.1.0");

  // the Tauri app run as an AppImage (updater.rs): where to get the .deb or .rpm, closed for good with Close
  const ic = noticeContent({ kind: "appimage", version: "1.3.4" });
  assert.equal(ic.title, "Brevduva no longer updates the AppImage.");
  assert.match(ic.text!, /\.deb .*\.rpm .*Nix/);
  assert.deepEqual(ic.buttons.map((b) => [b.action, b.label]), [["download", "Downloads"], ["close", "Close"]]);
  assert.equal(ic.dismiss, "close");

  assert.equal(noticeFor(idle, { current: "1.1.0", updated: null, dismissed: none }), null);
  assert.equal(noticeFor({ kind: "busy", what: "Checking…" }, { current: "1.1.0", updated: null, dismissed: none }), null);
});

test("one notice at a time: a waiting update first, then the updated note; Later hides one until the state changes", () => {
  assert.equal(noticeFor(ready, { current: "1.1.0", updated, dismissed: none })!.kind, "ready");
  assert.equal(noticeFor(available, { current: "1.1.0", updated, dismissed: none })!.kind, "available");
  // Later on the update: the updated note shows again behind it
  const later = new Set([noticeKey({ kind: "ready", version: "1.2.0" })]);
  assert.equal(noticeFor(ready, { current: "1.1.0", updated, dismissed: later })!.kind, "updated");
  assert.equal(noticeFor(ready, { current: "1.1.0", updated: null, dismissed: later }), null);
  // a newer version is a new notice, shown though the last one was put off
  assert.equal(noticeFor({ ...ready, version: "1.3.0" }, { current: "1.1.0", updated: null, dismissed: later })!.version, "1.3.0");
  // the same version going from available to ready is a change of state too
  const laterAvailable = new Set([noticeKey({ kind: "available", version: "1.2.0", current: "1.1.0" })]);
  assert.equal(noticeFor(ready, { current: "1.1.0", updated: null, dismissed: laterAvailable })!.kind, "ready");
});

test("the updated note is for the first start after an update only", () => {
  assert.equal(previousVersion({}), null); // a first install
  assert.equal(previousVersion({ port: 23456 }), "0.0.0"); // a version before 0.9.1 ran here
  assert.equal(previousVersion({ lastVersion: "0.9.0", port: 23456 }), "0.9.0");
  assert.equal(justUpdated(null, "0.9.1"), false);
  assert.equal(justUpdated("0.0.0", "0.9.1"), true);
  assert.equal(justUpdated("0.9.0", "0.9.1"), true);
  assert.equal(justUpdated("0.9.1", "0.9.1"), false); // the next start
  assert.equal(justUpdated("1.0.0", "0.9.1"), false); // gone back to an older version
});

test("a few plain lines from the version's changelog section", () => {
  const changelog = [
    "# Changelog", "", "## [Unreleased]", "",
    "## [1.1.0] - 2026-12-07", "", "Built on [NCMail 1.1.0](https://example.org).", "",
    "### Added",
    "- **Update notices:** a new version shows `Restart now` in the window, and the [release](https://x) is linked.",
    "  It also says what changed.",
    "- Second change.", "- Third change.", "- Fourth change.", "",
    "## [1.0.0] - 2026-12-01", "", "- Old.",
  ].join("\n");
  const section = changelogSection(changelog, "1.1.0");
  assert.ok(section.startsWith("Built on"));
  assert.ok(!section.includes("Old."));
  assert.equal(changelogSection(changelog, "9.9.9"), "");
  assert.deepEqual(highlights(section, 3, 200), [
    "Update notices: a new version shows Restart now in the window, and the release is linked. It also says what changed.",
    "Second change.", "Third change.",
  ]);
  const [cut] = highlights(section, 1, 40);
  assert.ok(cut!.length <= 40 && cut!.endsWith("…"), cut);
  assert.equal(changesUrl("1.1.0"), "https://github.com/martindahlswe/brevduva/blob/v1.1.0/CHANGELOG.md");
});

test("Download opens this system's package, or the release page when there is none", () => {
  assert.match(manualDownload(release, "linux", "x64"), /Brevduva-1\.2\.0-amd64\.deb$/);
  assert.match(manualDownload(release, "darwin", "arm64"), /Brevduva-1\.2\.0-arm64-mac\.dmg$/);
  assert.equal(manualDownload(release, "linux", "arm64"), release.html_url);
  assert.equal(manualDownload(release, "freebsd", "x64"), release.html_url);
  // only https links leave the app
  const odd: Release = { ...release, assets: [{ name: "Brevduva-1.2.0-amd64.deb", size: 1, browser_download_url: "file:///etc/passwd" }] };
  assert.equal(manualDownload(odd, "linux", "x64"), release.html_url);
});
