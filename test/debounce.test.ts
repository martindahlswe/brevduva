// A debounce per key (ui/src/debounce.ts): two calendars' colours changed close together are both saved.
import { test, mock } from "node:test";
import assert from "node:assert/strict";
import { keyedDebounce } from "../ui/src/debounce.ts";

test("each key keeps its own last call", () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const saved: string[] = [];
    const d = keyedDebounce(400);
    d.run("work", () => saved.push("work:red"));
    d.run("work", () => saved.push("work:blue")); // the picker passed through red
    mock.timers.tick(100);
    d.run("home", () => saved.push("home:green")); // another calendar before the first was saved
    mock.timers.tick(400);
    assert.deepEqual(saved, ["work:blue", "home:green"]);
    d.run("work", () => saved.push("work:x"));
    d.cancel();
    mock.timers.tick(1000);
    assert.equal(saved.length, 2);
  } finally { mock.timers.reset(); }
});
