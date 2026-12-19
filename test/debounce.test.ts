// A debounce per key (ui/src/debounce.ts): two calendars' colours changed close together are both saved.
import { test, mock } from "node:test";
import assert from "node:assert/strict";
import { closableTimer, keyedDebounce, latestOnly } from "../ui/src/debounce.ts";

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

// The composer's draft save (closableTimer): an upload that finishes after the composer closed saves nothing.
test("a closed timer starts nothing, and opens again", () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const saved: string[] = [];
    const d = closableTimer(4000);
    d.run(() => saved.push("first"));
    d.run(() => saved.push("second")); // a newer change puts the save off
    mock.timers.tick(4000);
    assert.deepEqual(saved, ["second"]);
    d.run(() => saved.push("pending"));
    d.close(); // the composer went away with a save waiting
    d.run(() => saved.push("late")); // a Nextcloud file arrives afterwards
    mock.timers.tick(10_000);
    assert.deepEqual(saved, ["second"]);
    d.open();
    d.run(() => saved.push("again"));
    d.cancel(); // sent or discarded
    mock.timers.tick(4000);
    assert.deepEqual(saved, ["second"]);
  } finally {
    mock.timers.reset();
  }
});

// Contacts and the folder list (latestOnly): the answer to an older request that arrives last is not shown.
test("only the newest request's answer counts", async () => {
  const ask = latestOnly();
  const shown: string[] = [];
  const answers = new Map<string, (v: string) => void>();
  const open = async (id: string) => {
    const n = ask.start();
    const card = await new Promise<string>((r) => answers.set(id, r));
    if (ask.isLatest(n)) shown.push(card);
  };
  const a = open("A"), b = open("B"); // A opened, then B before A's answer came
  answers.get("B")!("B");
  await b;
  answers.get("A")!("A"); // A's answer arrives last
  await a;
  assert.deepEqual(shown, ["B"]);
  const n = ask.start();
  assert.ok(ask.isLatest(n));
  ask.start(); // the selection was cleared
  assert.ok(!ask.isLatest(n));
});
