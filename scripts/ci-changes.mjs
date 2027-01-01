// What a change touches, for ci.yml's "changes" job: which of CI's jobs it needs.
//   git diff --name-only HEAD^1 HEAD | node scripts/ci-changes.mjs pull_request >> "$GITHUB_OUTPUT"
// Prints code=, nix=, full= and systems= lines.
//   code    anything but documentation (docs/, any .md file) and nix/source.json: the packages and the app are checked
//   nix     the Nix files or ci.yml itself: the Nix package is built
//   full    the whole check: the package on every system, and the Rust service's jobs (real servers, coverage). A pull
//           request that changes only the web UI (ui/src) and its tests (ui/test) can't change the Rust build, so
//           it is packaged and started on Linux alone (x86-64 and ARM); a push to main always gets the whole check
//   systems the package job's systems, as JSON
import { readFileSync } from "node:fs";

// (the ARM one is always GitHub's runner: vars.RUNNERS has no kept one for it)
export const LINUX_SYSTEMS = ["ubuntu-22.04", "ubuntu-22.04-arm"];
export const ALL_SYSTEMS = ["macos-latest", ...LINUX_SYSTEMS, "windows-latest"];

const isDocs = (f) => f.startsWith("docs/") || f.endsWith(".md") || f === "nix/source.json";
const isNix = (f) => f === "flake.nix" || f === "flake.lock" || f.startsWith("nix/") || f === ".github/workflows/ci.yml";
const isUiOnly = (f) => f.startsWith("ui/src/") || f.startsWith("ui/test/");

/** @param {string[]} files @param {string} event */
export function sortChanges(files, event) {
  const list = files.map((f) => f.trim()).filter(Boolean);
  // no list of files (should not happen): check everything
  if (!list.length) return { code: true, nix: true, full: true, systems: ALL_SYSTEMS };
  const code = list.some((f) => !isDocs(f));
  const nix = list.some(isNix);
  const full = code && (event !== "pull_request" || list.some((f) => !isDocs(f) && !isUiOnly(f)));
  return { code, nix, full, systems: full ? ALL_SYSTEMS : LINUX_SYSTEMS };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const r = sortChanges(readFileSync(0, "utf8").split("\n"), process.argv[2] ?? "");
  process.stdout.write(`code=${r.code}\nnix=${r.nix}\nfull=${r.full}\nsystems=${JSON.stringify(r.systems)}\n`);
}
