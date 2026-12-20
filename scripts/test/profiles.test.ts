// Cargo.toml's build profiles: what ships (release) and what CI checks (ci, which inherits release).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const cargo = readFileSync(new URL("../../Cargo.toml", import.meta.url), "utf8");

/** A [profile.<name>] table's keys and values, as written. */
function profile(name: string): Record<string, string> {
  const m = cargo.match(new RegExp(`^\\[profile\\.${name}\\]\\n((?:[^\\[\\n].*\\n?)*)`, "m"));
  assert.ok(m, `no [profile.${name}]`);
  const out: Record<string, string> = {};
  for (const line of (m[1] ?? "").split("\n")) {
    const kv = line.match(/^([\w-]+)\s*=\s*(.+?)\s*$/);
    if (kv) out[kv[1] ?? ""] = kv[2] ?? "";
  }
  return out;
}

test("the release build uses thin LTO over 16 codegen units, stripped", () => {
  const r = profile("release");
  assert.equal(r.lto, '"thin"');
  assert.equal(r["codegen-units"], "16");
  assert.equal(r.strip, "true");
});

test("the ci profile is the release build without LTO, not stripped", () => {
  const c = profile("ci");
  assert.equal(c.inherits, '"release"');
  assert.equal(c.lto, "false");
  assert.equal(c["codegen-units"], "16");
  assert.equal(c.strip, "false");
});
