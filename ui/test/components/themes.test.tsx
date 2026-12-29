// The system's accent colour in the desktop looks (ui/src/themes.ts): the text on it, and how much of it a button's text takes.
import { test } from "node:test";
import assert from "node:assert/strict";
import "./helpers.tsx";
const { buttonShare, textOn } = await import("../../src/themes.ts");

test("text on the accent is white on a dark one and dark on a light one; a deeper shade of blue takes white", () => {
  assert.equal(textOn("rgb(165, 80, 167)"), "#ffffff");
  assert.equal(textOn("rgb(255, 198, 0)"), "#1d1d1f");
  assert.equal(textOn("rgb(0, 122, 255)", 0.86), "#ffffff");
});

test("only a light accent gives a button's text less of itself", () => {
  assert.equal(buttonShare("rgb(0, 122, 255)"), null);
  for (const c of ["rgb(255, 198, 0)", "rgb(247, 130, 27)", "rgb(98, 186, 70)"]) assert.equal(buttonShare(c), "50%", c);
});
