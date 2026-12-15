// Contacts' keys (ui/src/contactKeys.ts): nothing acts on a contact that is not shown.
import { test } from "node:test";
import assert from "node:assert/strict";
import { contactKey } from "../ui/src/contactKeys.ts";

const one = { many: false, dupView: false, merging: false };
test("one contact open: e edits, Enter writes, arrows move", () => {
  assert.deepEqual(contactKey("e", one), { act: "edit", clearChosen: false });
  assert.deepEqual(contactKey("Enter", one), { act: "write", clearChosen: false });
  assert.deepEqual(contactKey("ArrowDown", one), { act: "down", clearChosen: false });
  assert.deepEqual(contactKey("ArrowUp", one), { act: "up", clearChosen: false });
  assert.deepEqual(contactKey("j", one), { act: "down", clearChosen: false });
  assert.deepEqual(contactKey("k", one), { act: "up", clearChosen: false });
  for (const k of ["#", "Delete", "Backspace"]) assert.deepEqual(contactKey(k, one), { act: "delete", clearChosen: false }, k);
  assert.equal(contactKey("x", one), null);
});
test("several chosen: e and Enter do nothing; an arrow lets go of the choice and moves on", () => {
  const many = { ...one, many: true };
  assert.equal(contactKey("e", many), null);
  assert.equal(contactKey("Enter", many), null);
  assert.equal(contactKey("#", many), null);
  assert.deepEqual(contactKey("j", many), { act: "down", clearChosen: true });
  assert.deepEqual(contactKey("ArrowDown", many), { act: "down", clearChosen: true });
  assert.deepEqual(contactKey("/", many), { act: "search", clearChosen: false });
  assert.deepEqual(contactKey("c", many), { act: "new", clearChosen: false });
});
test("the Duplicates view and a merge: the list's contacts are behind the merge panel", () => {
  for (const s of [{ ...one, dupView: true }, { ...one, many: true, merging: true }]) {
    for (const k of ["e", "Enter", "ArrowDown", "ArrowUp", "j", "k", "#", "Delete"]) assert.equal(contactKey(k, s), null, k);
    assert.equal(contactKey("/", s)?.act, "search");
  }
});
