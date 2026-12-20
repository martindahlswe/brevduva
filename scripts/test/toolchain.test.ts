// The Rust version (rust-toolchain.toml): one pinned version builds Brevduva everywhere, so a new Rust release can't
// change a build (or every CI cache key) until a pull request chooses it.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";

const read = (path: string) => readFileSync(new URL(`../../${path}`, import.meta.url), "utf8");
const toolchain = read("rust-toolchain.toml");
const channel = toolchain.match(/^channel = "([^"]+)"$/m)?.[1] ?? "";
const workflows = readdirSync(new URL("../../.github/workflows/", import.meta.url)).filter((f) => f.endsWith(".yml"));
const version = (v: string) => v.split(".").map(Number);
const atLeast = (a: string, b: string) => {
  const [x, y] = [version(a), version(b)];
  for (let i = 0; i < 3; i++) if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) > (y[i] ?? 0);
  return true;
};

test("rust-toolchain.toml names one exact version", () => {
  assert.match(channel, /^\d+\.\d+\.\d+$/, `channel = "${channel}"`);
  assert.match(toolchain, /^profile = "minimal"$/m);
});

test("the pinned toolchain has the formatter and the linter (a minimal one has neither)", () => {
  const components = toolchain.match(/^components = \[([^\]]*)\]$/m)?.[1] ?? "";
  for (const c of ["rustfmt", "clippy"]) assert.ok(components.includes(`"${c}"`), c);
});

test("the pinned version is at least every crate's rust-version", () => {
  const manifests = ["Cargo.toml", "src-tauri/Cargo.toml"];
  for (const m of manifests) {
    const v = read(m).match(/^rust-version = "([^"]+)"$/m)?.[1];
    if (v) assert.ok(atLeast(channel, v), `${m}: rust-version ${v} is newer than ${channel}`);
  }
});

test("no workflow installs a floating Rust or overrides the file", () => {
  for (const f of workflows) {
    const text = read(`.github/workflows/${f}`);
    assert.doesNotMatch(text, /rustup (toolchain install|default|override set) (stable|beta|nightly)\b/, f);
    assert.doesNotMatch(text, /rustup default /, f);
    assert.doesNotMatch(text, /dtolnay\/rust-toolchain|actions-rs\/toolchain/, f);
  }
});

test("every workflow that runs cargo installs the pinned version first", () => {
  for (const f of workflows) {
    const text = read(`.github/workflows/${f}`);
    // jobs, split at two-space-indented job ids
    for (const job of text.split(/\n(?=  [a-z0-9-]+:\n)/).slice(1)) {
      const runsCargo = /\n\s+(run: |)(cargo |node src-tauri\/stage\.mjs)/.test(job);
      if (runsCargo) assert.match(job, /rustup toolchain install --no-self-update/, `${f}: ${job.split("\n")[0]}`);
    }
  }
});
