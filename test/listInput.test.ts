// The message list's clicks and keys that are not commands (ui/src/listInput.ts): Enter on a focused button is the button's
// alone, and when a click finishes a double-click on a row.
import { test } from "node:test";
import assert from "node:assert/strict";
import { onControl, secondClick } from "../ui/src/listInput.ts";

/** A key event whose target is inside an element matching `selector` (or nothing). */
const keyOn = (selector: string | null) => ({ target: { closest: (s: string) => (selector && s.split(/,\s*/).includes(selector) ? {} : null) } }) as unknown as KeyboardEvent;

test("Enter on a button, a link or a field belongs to it (it does not also open the first message)", () => {
  assert.equal(onControl(keyOn(null)), false);
  assert.equal(onControl(keyOn("button")), true);
  assert.equal(onControl(keyOn("a[href]")), true);
  assert.equal(onControl(keyOn("input")), true);
  assert.equal(onControl({ target: null } as unknown as KeyboardEvent), false);
});

test("a double-click: a plain second click soon after, where the first was", () => {
  const first = { id: "7", t: 1000, x: 100, y: 50 };
  const click = (o: Partial<Parameters<typeof secondClick>[1]> = {}) => ({ timeStamp: 1200, clientX: 101, clientY: 51, detail: 2, metaKey: false, ctrlKey: false, shiftKey: false, altKey: false, ...o });
  assert.equal(secondClick(first, click()), true);
  assert.equal(secondClick(null, click()), false);
  assert.equal(secondClick(first, click({ detail: 1 })), false);
  assert.equal(secondClick(first, click({ timeStamp: 1600 })), false); // too late
  assert.equal(secondClick(first, click({ clientX: 140 })), false); // elsewhere
  assert.equal(secondClick(first, click({ metaKey: true })), false); // choosing, not opening
  assert.equal(secondClick(first, click({ shiftKey: true })), false);
});
