// Moved from src/notice.ts (Electron) in 1.6. The Tauri window uses only its Notice type (notice.ts, view.ts); the
// rest is the Electron app's logic, which updater.rs follows, kept with its tests (src-tauri/notice/test/notice.test.ts).
// The update notice shown inside the window (drawn by view.ts, from the preload script): which one to show for
// the updater's state, and the few lines of release notes shown after an update. Nothing here uses Electron, so it can be
// tested on its own (src-tauri/notice/test/notice.test.ts).
import { REPO, isNewer, type Release } from "./electron-update.ts";
/** The updater's state (what the Electron app's updater reported). */
export type UpdateState =
  | { kind: "idle" }
  | { kind: "busy"; what: string }
  | { kind: "available"; version: string; release: Release }    // cannot install itself: the user downloads it
  | { kind: "ready"; version: string; file: string };           // downloaded and checked: installed when the app quits

/** What the window shows. Links are opened by the main process from its own copy (see main.ts), never from the page. */
export type Notice =
  | { kind: "available"; version: string; current: string }   // this copy cannot update itself: the user downloads it
  | { kind: "ready"; version: string }                        // downloaded and checked: installed when the app quits
  | { kind: "updated"; version: string; highlights: string[] }; // shown once, on the first start of a new version

/** The notice's identity: Later or Close hides it until the notice changes to another one. */
export const noticeKey = (n: Notice) => `${n.kind}:${n.version}`;

/** One notice at a time: an update waiting comes before the "updated" note, which is only kept until it is closed. */
export function noticeFor(state: UpdateState, o: { current: string; updated: { version: string; highlights: string[] } | null; dismissed: ReadonlySet<string> }): Notice | null {
  const all: Notice[] = [];
  if (state.kind === "ready") all.push({ kind: "ready", version: state.version });
  if (state.kind === "available") all.push({ kind: "available", version: state.version, current: o.current });
  if (o.updated) all.push({ kind: "updated", ...o.updated });
  return all.find((n) => !o.dismissed.has(noticeKey(n))) ?? null;
}

/**
 * The version that ran here before this one, to tell whether this start is the first after an update. Remembered since
 * 0.9.1; before that, a saved port means an earlier version ran (it is saved on every start), so it counts as older.
 */
export function previousVersion(config: { lastVersion?: string; port?: number }): string | null {
  return config.lastVersion ?? (config.port ? "0.0.0" : null);
}

/** True when this start is the first one after updating (not after a first install, nor a downgrade). */
export function justUpdated(previous: string | null, current: string): boolean {
  return previous !== null && isNewer(current, previous);
}

/** Where the whole list of changes for a version is. */
export const changesUrl = (version: string) => `https://github.com/${REPO}/blob/v${version}/CHANGELOG.md`;

/** The section of CHANGELOG.md for a version, without its heading ("" when there is none). */
export function changelogSection(changelog: string, version: string): string {
  const lines = changelog.split(/\r?\n/);
  const start = lines.findIndex((l) => l.startsWith(`## [${version}]`));
  if (start < 0) return "";
  const end = lines.findIndex((l, i) => i > start && l.startsWith("## "));
  return lines.slice(start + 1, end < 0 ? undefined : end).join("\n").trim();
}

/** The first few changes of a changelog section, as plain text: one line each, cut at a word when long. */
export function highlights(section: string, max = 3, width = 110): string[] {
  const items: string[] = [];
  for (const line of section.split(/\r?\n/)) {
    if (/^- /.test(line)) items.push(line.slice(2));
    else if (/^\s+\S/.test(line) && items.length) items[items.length - 1] += ` ${line.trim()}`;
  }
  return items.slice(0, max).map((t) => {
    const plain = t.replace(/\[([^\]]+)\]\([^)]*\)/g, "$1").replace(/\*\*|__|`/g, "").replace(/\s+/g, " ").trim();
    if (plain.length <= width) return plain;
    const cut = plain.slice(0, width - 1);
    return `${cut.slice(0, cut.lastIndexOf(" ") > width / 2 ? cut.lastIndexOf(" ") : cut.length).replace(/[\s,;:.(-]+$/, "")}…`;
  });
}

/**
 * What Download opens for a copy that cannot update itself: this system's package in the release (the .deb on Linux, the
 * disk image on a Mac), or the release page when there is none.
 */
export function manualDownload(release: Release, platform: string, arch: string): string {
  const v = release.tag_name.replace(/^v/, "");
  const name = platform === "linux" ? `Brevduva-${v}-${arch === "x64" ? "amd64" : arch}.deb`
    : platform === "darwin" ? `Brevduva-${v}-${arch}-mac.dmg`
    : platform === "win32" ? `Brevduva-${v}-${arch}-setup.exe`
    : null;
  const asset = name ? release.assets.find((a) => a.name === name) : undefined;
  return asset && /^https:\/\//.test(asset.browser_download_url) ? asset.browser_download_url : release.html_url;
}
