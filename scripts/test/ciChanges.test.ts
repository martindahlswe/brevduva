// scripts/ci-changes.mjs: which of CI's jobs a change needs. A pull request that changes only the web UI and the Node
// tests (ui/test) is packaged on Linux alone; anything else, and every push to main, gets the whole check on every system.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { ALL_SYSTEMS, sortChanges } from "../ci-changes.mjs";

const LINUX = ["ubuntu-22.04", "ubuntu-22.04-arm"];

test("a pull request that changes only the web UI and its tests: Linux alone, no Rust service jobs", () => {
  assert.deepEqual(sortChanges(["ui/src/Settings.tsx", "ui/src/locales/sv/settings.ts", "ui/test/components/settings.test.tsx"], "pull_request"),
    { code: true, nix: false, full: false, systems: LINUX });
});

test("UI changes with documentation are still UI only", () => {
  assert.deepEqual(sortChanges(["ui/src/App.tsx", "CHANGELOG.md", "docs/settings.md"], "pull_request").systems, LINUX);
});

test("anything outside ui/src and ui/test gets the whole check", () => {
  for (const other of ["src-tauri/src/main.rs", "crates/core/src/lib.rs", "ui/package.json", "ui/vite.config.ts", "ui/index.html",
    "ui/public/icon.png", "ui/shared/types.ts", "package.json", "pnpm-lock.yaml", "Cargo.lock", ".github/workflows/release.yml", "scripts/version.mjs", "scripts/test/version.test.ts", "src-tauri/notice/test/notice.test.ts"]) {
    assert.deepEqual(sortChanges(["ui/src/App.tsx", other], "pull_request"), { code: true, nix: false, full: true, systems: ALL_SYSTEMS }, other);
  }
});

test("a push to main, or a run started by hand, always gets the whole check", () => {
  for (const event of ["push", "workflow_dispatch"]) {
    assert.deepEqual(sortChanges(["ui/src/Settings.tsx"], event), { code: true, nix: false, full: true, systems: ALL_SYSTEMS }, event);
  }
});

test("documentation only: no package, no Rust service jobs", () => {
  for (const event of ["pull_request", "push"]) {
    const r = sortChanges(["docs/releasing.md", "README.md"], event);
    assert.deepEqual([r.code, r.full, r.nix], [false, false, false], event);
  }
});

test("nix/source.json builds the Nix package and nothing else", () => {
  for (const event of ["pull_request", "push"]) {
    const r = sortChanges(["nix/source.json"], event);
    assert.deepEqual([r.code, r.full, r.nix], [false, false, true], event);
  }
});

test("Nix files and ci.yml build the Nix package; ci.yml is code", () => {
  assert.equal(sortChanges(["flake.lock"], "pull_request").nix, true);
  assert.equal(sortChanges(["nix/package.nix"], "pull_request").nix, true);
  assert.deepEqual(sortChanges([".github/workflows/ci.yml"], "pull_request"), { code: true, nix: true, full: true, systems: ALL_SYSTEMS });
});

test("no list of files: check everything", () => {
  assert.deepEqual(sortChanges([], "push"), { code: true, nix: true, full: true, systems: ALL_SYSTEMS });
  assert.deepEqual(sortChanges(["", "  "], "pull_request"), { code: true, nix: true, full: true, systems: ALL_SYSTEMS });
});

test("the command prints GitHub output lines", () => {
  const script = new URL("../ci-changes.mjs", import.meta.url).pathname;
  const r = spawnSync(process.execPath, [script, "pull_request"], { input: "ui/src/Settings.tsx\nui/test/i18n.test.ts\n", encoding: "utf8" });
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.stdout, `code=true\nnix=false\nfull=false\nsystems=["ubuntu-22.04","ubuntu-22.04-arm"]\n`);
});

test("ci.yml uses it: the package's systems come from it, and the Rust service jobs follow full", () => {
  const ci = readFileSync(new URL("../../.github/workflows/ci.yml", import.meta.url), "utf8");
  assert.match(ci, /node scripts\/ci-changes\.mjs "\$GITHUB_EVENT_NAME"/);
  assert.match(ci, /os: \$\{\{ fromJSON\(needs\.changes\.outputs\.systems\) \}\}/);
  const job = (id: string) => ci.split(`\n  ${id}:\n`)[1]?.split(/\n {2}[a-z0-9-]+:\n/)[0] ?? "";
  assert.match(job("linux-x64"), /if: needs\.changes\.outputs\.full == 'true'/);
  assert.match(job("coverage"), /if: needs\.changes\.outputs\.full == 'true'/);
  assert.match(job("package"), /if: needs\.changes\.outputs\.code == 'true'/);
});
