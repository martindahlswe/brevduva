// People on the user's Nextcloud (ui/src/people.ts): lookups asked within a moment go in one request, and a lookup
// without the status doesn't stand in for one with it (the sender's dot in the reader was missing for a minute).
import { test } from "node:test";
import assert from "node:assert/strict";
import { askPeople, forgetPeople, personNow } from "../ui/src/people.ts";

const asked: string[] = [];
globalThis.fetch = (async (url: string) => {
  asked.push(url);
  const status = url.includes("status=1");
  const people = { "johan.berg@example.test": { user: "johan", name: "Johan Berg", ...(status ? { status: { status: "online", message: null, icon: null, clearAt: null } } : {}) } };
  return new Response(JSON.stringify({ people }), { status: 200, headers: { "content-type": "application/json" } });
}) as typeof fetch;
const settle = () => new Promise((r) => setTimeout(r, 80));

test("addresses asked together go in one request; ones with no account are known as none", async () => {
  forgetPeople(); asked.length = 0;
  askPeople(["Johan.Berg@example.test", "nobody@example.test"], null);
  askPeople(["johan.berg@example.test"], null); // the same again: not asked twice
  await settle();
  assert.equal(asked.length, 1);
  assert.match(asked[0]!, /^\/api\/nextcloud\/people\?emails=/);
  assert.deepEqual(personNow("johan.berg@example.test", null), { user: "johan", name: "Johan Berg" });
  assert.equal(personNow("nobody@example.test", null), null);
});

test("a lookup without the status doesn't stand in for one with it", async () => {
  forgetPeople(); asked.length = 0;
  askPeople(["johan.berg@example.test"], null, false);
  askPeople(["johan.berg@example.test"], null, true);
  await settle();
  assert.equal(asked.length, 2);
  assert.equal(personNow("johan.berg@example.test", null, true)?.status?.status, "online");
  // and a later answer without the status keeps the fresh one that has it
  askPeople(["johan.berg@example.test"], null, true);
  await settle();
  assert.equal(asked.length, 2);
});
