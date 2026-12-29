// Where the keyboard focus goes when a dialog closes (ui/src/modalFocus.ts).
import { test } from "node:test";
import assert from "node:assert/strict";
import { installModalFocus } from "../../src/modalFocus.ts";

const later = () => new Promise((r) => setTimeout(r, 60));
const key = () => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Delete", shiftKey: true, bubbles: true }));
/** A dialog opened by a key and closed again. */
async function openAndClose() {
  key();
  const layer = document.createElement("div");
  layer.className = "modal-backdrop";
  layer.innerHTML = '<div role="alertdialog"><button>Cancel</button></div>';
  document.body.append(layer);
  await later();
  assert.ok(layer.contains(document.activeElement), "the focus is in the dialog");
  layer.remove();
  await later();
}

test("a closed dialog gives the focus back to what had it, and to nothing when nothing had", async () => {
  installModalFocus();
  const search = document.createElement("input");
  document.body.append(search);
  search.focus();
  await openAndClose();
  assert.equal(document.activeElement === search, true, "back in the field");
  // the field was left before the key was pressed: the next key is for the list, not for the field
  search.blur();
  await openAndClose();
  assert.equal(document.activeElement === document.body, true, "not in the field used earlier");
  search.remove();
});
