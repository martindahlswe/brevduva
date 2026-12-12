// The split inbox's switch as each window knows it (ui/src/splitStore.ts): a change made in one window (Settings) reaches
// the others through the setting they share, and the Inbox waits for the tabs only when it was split last time.
import { test } from "node:test";
import assert from "node:assert/strict";
import { listWaitsForSplit, splitStore } from "../ui/src/splitStore.ts";

/** localStorage shared by two windows; a write is seen by the other window (the storage event), as in a browser. */
function shared(initial = false) {
  let value = initial;
  const windows: (() => void)[] = [];
  const window = () => {
    const store = splitStore({ get: () => value, set: (on) => { value = on; windows.forEach((w) => w()); } });
    windows.push(() => store.stored());
    return store;
  };
  return { window, value: () => value };
}

test("switching the split inbox in the Settings window reaches the main window at once", () => {
  const ls = shared();
  const main = ls.window(), settings = ls.window();
  const seen: boolean[] = [];
  main.subscribe((on) => seen.push(on));
  main.tell(false); // the main window asked the server at startup
  settings.tell(true); // Settings switched it on (the server's answer to the change)
  assert.equal(main.get(), true);
  assert.deepEqual(seen, [false, true]);
  assert.equal(ls.value(), true);
  settings.tell(false);
  assert.equal(main.get(), false);
  assert.deepEqual(seen, [false, true, false]);
});

test("another setting changing is not a change of the split inbox", () => {
  const ls = shared(true);
  const main = ls.window();
  let calls = 0;
  main.subscribe(() => calls++);
  main.stored(); // (any setting written in another window fires the storage event)
  assert.equal(calls, 0);
  assert.equal(main.get(), null); // still not asked: the server says
  assert.equal(main.lastKnown(), true);
});

test("a window that starts knows what it was last time; the server's answer wins", () => {
  const ls = shared(true);
  const w = ls.window();
  assert.equal(w.get(), null);
  assert.equal(w.lastKnown(), true);
  w.tell(false);
  assert.equal(w.lastKnown(), false);
});

test("the Inbox waits for its tabs only when it was split last time and that is not known yet", () => {
  assert.equal(listWaitsForSplit(false, true, true, false), true);
  assert.equal(listWaitsForSplit(false, false, true, false), false); // never turned on: the classic Inbox at once
  assert.equal(listWaitsForSplit(true, true, true, false), false); // known
  assert.equal(listWaitsForSplit(false, true, false, false), false); // another folder
  assert.equal(listWaitsForSplit(false, true, true, true), false); // a search
});
