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

/** A workflow's jobs by id: each job's text up to the next. */
function jobs(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const part of text.split(/\n(?=  [a-z0-9-]+:\n)/).slice(1)) out[part.match(/^  ([a-z0-9-]+):/)?.[1] ?? ""] = part;
  return out;
}

test("the core rule runs in the quick checks job, before any build", () => {
  const j = jobs(ci);
  assert.match(j.checks ?? "", /bash scripts\/check-core\.sh/);
  assert.match(j.checks ?? "", /rustup toolchain install --no-self-update/);
  assert.doesNotMatch(j.package ?? "", /check-core\.sh/);
});

test("clippy blocks: any warning fails the package job", () => {
  const step = (jobs(ci).package ?? "").split(/\n(?=\s+- (?:name|uses|run):)/).find((s) => s.includes("cargo clippy")) ?? "";
  assert.match(step, /cargo clippy --workspace --all-targets .*-- -D warnings/);
  assert.doesNotMatch(step, /continue-on-error/);
});

test("the Rust formatting is checked in the quick checks job, with the repository's rustfmt.toml", () => {
  assert.match(jobs(ci).checks ?? "", /cargo fmt --all --check/);
  const fmt = readFileSync(new URL("../../rustfmt.toml", import.meta.url), "utf8");
  assert.match(fmt, /^max_width = 120$/m);
});

test("the dependency audits are audit.yml's: weekly and on lockfile changes, not in every pull request's CI", () => {
  const audit = read("audit.yml");
  for (const [name, text] of [["ci.yml", ci], ["release.yml", release], ["warm-cache.yml", warm]] as const) {
    assert.doesNotMatch(text, /pnpm audit|cargo audit/, name);
  }
  assert.match(audit, /pnpm audit --audit-level high/);
  assert.match(audit, /cargo install cargo-audit --version [\d.]+ --locked/);
  assert.match(audit, /\n {2}schedule:\n {4}- cron:/);
  for (const lock of ["pnpm-lock.yaml", "Cargo.lock"]) assert.ok((audit.match(new RegExp(lock.replace(".", "\\."), "g")) ?? []).length >= 2, lock);
});

test("the one-time formatting commit is left out of git blame", () => {
  const revs = readFileSync(new URL("../../.git-blame-ignore-revs", import.meta.url), "utf8");
  const commits = revs.split("\n").filter((l) => l && !l.startsWith("#"));
  assert.ok(commits.length >= 1);
  for (const c of commits) assert.match(c, /^[0-9a-f]{40}$/, c);
});
