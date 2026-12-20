// The CI workflows' caches (.github/workflows): pull requests start from the Rust build warm-cache.yml saves after
// each merge, under the keys ci.yml's jobs restore. If the two drift apart (another key, another llama.cpp setting,
// another build), pull requests silently build from nothing again, as they did when main moved to kept runners.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const read = (name: string) => readFileSync(new URL(`../../.github/workflows/${name}`, import.meta.url), "utf8");
const ci = read("ci.yml");
const warm = read("warm-cache.yml");
const release = read("release.yml");

/** Each rust-cache step: its lines up to the next step. */
function rustCacheSteps(text: string): string[] {
  const steps = text.split(/\n(?=\s+- (?:name|uses|run):)/);
  return steps.filter((s) => s.includes("Swatinem/rust-cache@"));
}

/** The top-level env lines that rust-cache hashes into its key or that change the native build. */
function buildEnv(text: string): string[] {
  const top = text.split(/\njobs:\n/)[0] ?? "";
  return top.split("\n").map((l) => l.trim()).filter((l) => /^(GGML_|CMAKE_|CARGO_|RUST)/.test(l)).sort();
}

test("ci.yml restores the Rust build on GitHub's runners only, and never saves it", () => {
  const steps = rustCacheSteps(ci);
  assert.equal(steps.length, 2);
  for (const s of steps) {
    assert.match(s, /if: runner\.environment == 'github-hosted'/);
    assert.match(s, /save-if: "false"/);
    assert.match(s, /cache-bin: "false"/);
  }
});

test("warm-cache.yml saves under the keys ci.yml restores", () => {
  const key = (s: string) => s.match(/shared-key: (\S+)/)?.[1];
  const restored = rustCacheSteps(ci).map(key).sort();
  const saved = rustCacheSteps(warm).map(key).sort();
  assert.deepEqual(restored, ["linux-x64", "package"]);
  assert.deepEqual(saved, restored);
  for (const s of rustCacheSteps(warm)) assert.doesNotMatch(s, /save-if/);
});

test("both build llama.cpp the same way (the settings are part of the key, and of what gets built)", () => {
  assert.ok(buildEnv(ci).length >= 5);
  assert.deepEqual(buildEnv(warm), buildEnv(ci));
});

test("warm-cache.yml builds what ci.yml builds", () => {
  assert.match(ci, /BREVDUVA_PROFILE: ci/);
  assert.match(warm, /BREVDUVA_PROFILE: ci/);
  for (const cmd of ["node src-tauri/stage.mjs --bundle --bench", "cargo build -p brevduva-http"]) {
    assert.ok(ci.includes(cmd), `ci.yml: ${cmd}`);
    assert.ok(warm.includes(cmd), `warm-cache.yml: ${cmd}`);
  }
  assert.ok(ci.includes("cargo test --profile ci --workspace"));
  assert.ok(warm.includes("cargo test --profile ci --workspace --no-run"));
  // the server tests, crate by crate
  for (const crate of [...ci.matchAll(/cargo test -p (\S+) --lib -- --ignored/g)].map((m) => m[1] ?? "")) {
    assert.ok(warm.includes(`cargo test -p ${crate} --lib --no-run`), `warm-cache.yml: ${crate}'s server tests`);
  }
  // the same Tauri command-line tool
  const tauriCli = (t: string) => [...t.matchAll(/@tauri-apps\/cli@(\S+)/g)].map((m) => m[1] ?? "");
  assert.deepEqual([...new Set(tauriCli(warm))], [...new Set(tauriCli(ci))]);
});

test("pnpm's cache is GitHub's runners' only (a kept runner keeps its store)", () => {
  for (const [name, text] of [["ci.yml", ci], ["release.yml", release]] as const) {
    assert.doesNotMatch(text, /^\s+cache: pnpm$/m, name);
  }
});

test("a warm-up runs to the end (a newer merge waits, it doesn't cancel it)", () => {
  assert.match(warm, /\nconcurrency:\n {2}group: warm-cache\n {2}cancel-in-progress: false\n/);
});
