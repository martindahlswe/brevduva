// After the open message is deleted or moved, the next one opens (ui/src/nextAfter.ts).
import { test } from "node:test";
import assert from "node:assert/strict";
import { nextAfter } from "../ui/src/nextAfter.ts";

const rows = ["a", "b", "c", "d"];
const key = (r: string) => r;

test("the row below opens", () => {
  assert.equal(nextAfter(rows, key, "b", new Set(["b"])), "c");
});

test("the last row: the one above opens", () => {
  assert.equal(nextAfter(rows, key, "d", new Set(["d"])), "c");
});

test("rows removed together are skipped", () => {
  assert.equal(nextAfter(rows, key, "b", new Set(["b", "c"])), "d");
  assert.equal(nextAfter(rows, key, "c", new Set(["c", "d"])), "b");
});

test("nothing left: nothing opens", () => {
  assert.equal(nextAfter(rows, key, "a", new Set(rows)), null);
  assert.equal(nextAfter(["a"], key, "a", new Set(["a"])), null);
});

test("the open row stays: nothing changes", () => {
  assert.equal(nextAfter(rows, key, "a", new Set(["b"])), null);
  assert.equal(nextAfter(rows, key, null, new Set(["b"])), null);
  assert.equal(nextAfter(rows, key, "x", new Set(["x"])), null);
});
