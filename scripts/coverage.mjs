// How much of the code the tests run, per crate and per UI folder, from LCOV files (CI's coverage job; by hand too):
//   node scripts/coverage.mjs rust.lcov [ui.lcov …]
// Rust: lines from a file's #[cfg(test)] module on, tests/ folders and the test-only files (live_*, fake_*, scripted.rs,
// testkit.rs) are left out, so the tests themselves don't count as covered code. Prints a Markdown table, also to $GITHUB_STEP_SUMMARY when set.
// Report only: it fails on nothing.
import { appendFileSync, existsSync, readdirSync, readFileSync } from "node:fs";
import { basename, relative, resolve } from "node:path";

const root = resolve(new URL("..", import.meta.url).pathname);
const areas = [
  ["core/store/", "core/store"], ["core/time/", "core/time"], ["core/mail/", "core/mail"], ["core/dav/", "core/dav"], ["core/secure/", "core/secure"],
  ["core/sieve/", "core/sieve"], ["core/nextcloud/", "core/nextcloud"], ["core/llm/", "core/llm"], ["core/src/", "core"],
  ["adapters/http/", "adapters/http"], ["adapters/tauri/", "adapters/tauri"], ["src-tauri/notice/", "src-tauri/notice (update notice)"], ["src-tauri/", "src-tauri"],
  ["ui/src/", "ui/src"], ["ui/shared/", "ui/shared"],
];

/** LCOV → Map(file → Map(line → hits)) */
function read(path) {
  const files = new Map();
  let cur = null;
  for (const l of readFileSync(path, "utf8").split("\n")) {
    if (l.startsWith("SF:")) {
      const f = resolve(root, l.slice(3).trim());
      cur = files.get(f) ?? new Map();
      files.set(f, cur);
    } else if (l.startsWith("DA:") && cur) {
      const [n, c] = l.slice(3).split(",");
      cur.set(Number(n), Math.max(cur.get(Number(n)) ?? 0, Number(c)));
    }
  }
  return files;
}

// one file in several LCOV files (the UI's tests and its screens' tests): a line counts as run if any of them ran it
const merged = new Map();
for (const path of process.argv.slice(2)) {
  for (const [file, lines] of read(path)) {
    const m = merged.get(file) ?? new Map();
    for (const [n, c] of lines) m.set(n, Math.max(m.get(n) ?? 0, c));
    merged.set(file, m);
  }
}
// UI files no test loads aren't in Node's LCOV at all (a screen no test renders): they count with every line that isn't
// blank or only a comment, none of them run
for (const dir of ["ui/src", "ui/shared"]) {
  if (!existsSync(resolve(root, dir))) continue;
  for (const rel of readdirSync(resolve(root, dir), { recursive: true })) {
    const file = resolve(root, dir, rel);
    if (!/\.(ts|tsx)$/.test(file) || /\.d\.ts$|\.test\.tsx?$/.test(file) || file.includes("node_modules") || merged.has(file)) continue;
    const m = new Map();
    readFileSync(file, "utf8").split("\n").forEach((s, i) => { if (s.trim() && !/^\s*(\/\/|\/?\*)/.test(s)) m.set(i + 1, 0); });
    merged.set(file, m);
  }
}

const totals = new Map();
const perFile = [];
{
  for (const [file, lines] of merged) {
    const rel = relative(root, file);
    if (rel.startsWith("..") || rel.includes("node_modules") || rel.split("/").includes("test") || rel.includes("/tests/")) continue;
    // test-only files: live tests, and the fake servers and kits other crates' tests use (test-support feature)
    if (/^(live_|fake_)|^(scripted|testkit)\.rs$/.test(basename(rel)) || !existsSync(file)) continue;
    const area = areas.find(([p]) => rel.startsWith(p))?.[1];
    if (!area) continue;
    let cut = Infinity;
    if (rel.endsWith(".rs")) {
      const i = readFileSync(file, "utf8").split("\n").findIndex((s) => s.trim() === "#[cfg(test)]");
      if (i >= 0) cut = i + 1;
    }
    let all = 0, hit = 0;
    for (const [n, c] of lines) if (n < cut) { all++; if (c > 0) hit++; }
    const t = totals.get(area) ?? { all: 0, hit: 0 };
    t.all += all; t.hit += hit;
    totals.set(area, t);
    perFile.push({ rel, all, hit });
  }
}

const pct = (h, a) => (a ? `${((100 * h) / a).toFixed(1)} %` : "–");
const out = ["### Test coverage (lines)", "", "| Area | Lines covered | |", "|---|---:|---:|"];
let A = 0, H = 0;
for (const [, area] of areas) {
  const t = totals.get(area);
  if (!t) continue;
  A += t.all; H += t.hit;
  out.push(`| ${area} | ${pct(t.hit, t.all)} | ${t.hit} / ${t.all} |`);
}
out.push(`| **all** | **${pct(H, A)}** | ${H} / ${A} |`, "", "Most lines not covered:", "");
for (const f of perFile.sort((a, b) => b.all - b.hit - (a.all - a.hit)).slice(0, 15)) {
  out.push(`- \`${f.rel}\`: ${f.all - f.hit} of ${f.all} (${pct(f.hit, f.all)} covered)`);
}
const text = out.join("\n") + "\n";
process.stdout.write(text);
if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, text);
