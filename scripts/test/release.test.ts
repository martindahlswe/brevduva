// The release's own checks: it waits for main's CI on the tagged commit and stops unless it passed
// (scripts/ci-green.mjs), and the binary that ships starts before anything is uploaded (start-release.mjs).
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { latestRun, verdict, waitForCi, type Run } from "../ci-green.mjs";
import { findFile, releaseBinary, startCheck } from "../../src-tauri/checks/start-release.mjs";

const run = (over: Partial<Run>): Run => ({ databaseId: 1, status: "completed", conclusion: "success", event: "push", headBranch: "main", createdAt: "2026-12-20T10:00:00Z", ...over });

test("the run that counts: main's push run, the newest", () => {
  assert.equal(latestRun([]), null);
  const runs = [
    run({ databaseId: 1, createdAt: "2026-12-20T10:00:00Z", conclusion: "failure" }),
    run({ databaseId: 2, createdAt: "2026-12-20T11:00:00Z" }),
    run({ databaseId: 3, createdAt: "2026-12-20T12:00:00Z", event: "pull_request", headBranch: "claude/x" }),
  ];
  assert.equal(latestRun(runs)?.databaseId, 2);
});

test("passed only when the run completed with success", () => {
  assert.equal(verdict(null).state, "wait");
  assert.equal(verdict(run({ status: "in_progress", conclusion: "" })).state, "wait");
  assert.equal(verdict(run({})).state, "passed");
  for (const c of ["failure", "cancelled", "timed_out"]) assert.equal(verdict(run({ conclusion: c })).state, "failed");
});

/** A clock that moves only when the check sleeps. */
function clock() {
  let t = 0;
  return { now: () => t, sleep: async (ms: number) => { t += ms; } };
}

test("waits while CI runs, then passes", async () => {
  const answers = [[], [run({ status: "queued", conclusion: "" })], [run({ status: "in_progress", conclusion: "" })], [run({})]];
  const c = clock();
  const v = await waitForCi({ list: () => answers.shift() ?? [run({})], ...c, log: () => {} });
  assert.equal(v.state, "passed");
  assert.equal(c.now(), 3 * 30_000);
});

test("stops when CI failed", async () => {
  const v = await waitForCi({ list: () => [run({ conclusion: "failure" })], ...clock(), log: () => {} });
  assert.equal(v.state, "failed");
  assert.match(v.why, /ended failure/);
});

test("stops when no run appears for the commit", async () => {
  const v = await waitForCi({ list: () => [], ...clock(), findMinutes: 10, log: () => {} });
  assert.equal(v.state, "failed");
  assert.match(v.why, /no CI run for this commit after 10 minutes/);
});

test("stops when CI isn't done in time", async () => {
  const v = await waitForCi({ list: () => [run({ status: "in_progress", conclusion: "" })], ...clock(), limitMinutes: 5, log: () => {} });
  assert.equal(v.state, "failed");
  assert.match(v.why, /not done after 5 minutes/);
});

/** A stand-in app: node running a script that may make the database in BREVDUVA_SPIKE_DATA and may stay up. */
function fakeApp(body: string): { command: string; args: string[] } {
  const dir = mkdtempSync(join(tmpdir(), "brevduva-fake-app-"));
  const file = join(dir, "app.mjs");
  writeFileSync(file, `import { mkdirSync, writeFileSync } from "node:fs"; import { join } from "node:path";\nconst data = process.env.BREVDUVA_SPIKE_DATA;\n${body}\n`);
  return { command: process.execPath, args: [file] };
}

test("the start check: still running with its database is a pass", async () => {
  const app = fakeApp(`mkdirSync(join(data, "db"), { recursive: true }); writeFileSync(join(data, "db", "brevduva.sqlite"), ""); setInterval(() => {}, 1000);`);
  const r = await startCheck({ ...app, seconds: 1 });
  assert.equal(r.ok, true, r.reason);
});

test("the start check: an app that ends early fails", async () => {
  const app = fakeApp(`writeFileSync(join(data, "brevduva.sqlite"), ""); process.exit(3);`);
  const r = await startCheck({ ...app, seconds: 2 });
  assert.equal(r.ok, false);
  assert.match(r.reason, /ended after less than 2 s/);
});

test("the start check: no database fails", async () => {
  const app = fakeApp(`setInterval(() => {}, 1000);`);
  const r = await startCheck({ ...app, seconds: 1 });
  assert.equal(r.ok, false);
  assert.match(r.reason, /no brevduva\.sqlite/);
});

test("findFile looks in subfolders", () => {
  const dir = mkdtempSync(join(tmpdir(), "brevduva-find-"));
  mkdirSync(join(dir, "a", "b"), { recursive: true });
  writeFileSync(join(dir, "a", "b", "x.sqlite"), "");
  assert.equal(findFile(dir, "x.sqlite"), true);
  assert.equal(findFile(dir, "y.sqlite"), false);
});

test("the binary that ships: the macOS bundle's, else target/release's", () => {
  const target = mkdtempSync(join(tmpdir(), "brevduva-target-"));
  const env = { CARGO_TARGET_DIR: target, BREVDUVA_PROFILE: "ci" };
  const macos = join(target, "release", "bundle", "macos", "Brevduva.app", "Contents", "MacOS");
  mkdirSync(macos, { recursive: true });
  writeFileSync(join(macos, "brevduva"), "");
  assert.equal(releaseBinary({ root: "/repo", env, platform: "darwin" }), join(macos, "brevduva"));
  assert.equal(releaseBinary({ root: "/repo", env, platform: "linux" }), join(target, "release", "brevduva"));
  assert.equal(releaseBinary({ root: "/repo", env, platform: "win32" }), join(target, "release", "brevduva.exe"));
});

test("release.yml checks CI before the draft and starts the app before the upload", () => {
  const yml = readFileSync(new URL("../../.github/workflows/release.yml", import.meta.url), "utf8");
  const at = (s: string) => { const i = yml.indexOf(s); assert.ok(i >= 0, s); return i; };
  assert.ok(at("node scripts/ci-green.mjs") < at("name: Create the draft"));
  assert.ok(at("node src-tauri/stage.mjs --release") < at("node src-tauri/checks/start-release.mjs"));
  assert.ok(at("node src-tauri/checks/start-release.mjs") < at("name: Add the packages to the draft release"));
  assert.match(yml, /actions: read/);
});
