// The search field's buttons (ui/src/smart.css): "Ask in plain words" stays at the right edge, with or without the ✕.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const css = (f: string) => readFileSync(new URL(`../src/${f}`, import.meta.url), "utf8");
const right = (file: string, selector: string) => {
  const rule = css(file).split("\n").find((l) => l.startsWith(`${selector} {`));
  assert.ok(rule, `${file}: ${selector}`);
  return Number(/[ ;]right: (\d+)px/.exec(rule)?.[1]);
};

test("the question mark is at the search field's edge, and the ✕ beside it", () => {
  const edge = right("styles.css", ".search-clear");
  assert.equal(right("smart.css", ".smart-ask-btn"), edge);
  assert.ok(right("smart.css", ".search:has(.smart-ask-btn) .search-clear") >= edge + 26, "the two do not overlap");
});
