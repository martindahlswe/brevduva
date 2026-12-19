// The read cache (ui/src/cache.ts): the list paths every screen shares, what is kept in memory and what in the window's
// storage, requests asked twice at once sharing one fetch, and the last view the app starts with.
import { test } from "node:test";
import assert from "node:assert/strict";

/** The window's storage: items as own properties, as a browser's (clearPersisted walks Object.keys). */
class Storage {
  getItem(k: string) { return Object.hasOwn(this, k) ? (this as any)[k] as string : null; }
  setItem(k: string, v: string) { (this as any)[k] = String(v); }
  removeItem(k: string) { delete (this as any)[k]; }
}
const storage = new Storage();
(globalThis as any).localStorage = storage;
const reset = () => { for (const k of Object.keys(storage)) storage.removeItem(k); };

const fetched: string[] = [];
let answer: (path: string) => Response = () => Response.json({});
globalThis.fetch = (async (url: string) => { fetched.push(url); return answer(url); }) as typeof fetch;

const { clearPersisted, lastView, listPath, load, openingListPath, patchCached, peek, persistEnabled, prefetch, primeLastView, put, rememberView } = await import("../ui/src/cache.ts");
const settle = () => new Promise((r) => setTimeout(r, 0));

test("a folder's first page has one path, with only what differs from the defaults", () => {
  assert.equal(listPath("12"), "/folders/12/messages?limit=50");
  assert.equal(listPath("12", { filter: "all", sort: "date_desc" }), "/folders/12/messages?limit=50");
  assert.equal(listPath("12", { filter: "unread", sort: "date_asc", threads: true, preview: true, category: "updates" }),
    "/folders/12/messages?limit=50&filter=unread&sort=date_asc&threads=1&preview=1&category=updates");
  // conversations only when sorted by date
  assert.equal(listPath("12", { sort: "from_asc", threads: true }), "/folders/12/messages?limit=50&sort=from_asc");
  // lists across accounts: no preview, and a smart folder says which
  assert.equal(listPath("unified", { preview: true, threads: true }), "/unified/messages?limit=50&threads=1");
  assert.equal(listPath("vip"), "/vips/messages?limit=50");
  assert.equal(listPath("unified:starred"), "/unified/messages?limit=50&scope=starred");
});

test("the first page a folder opens on follows the saved order, conversations and layout", () => {
  reset();
  assert.equal(openingListPath("12"), "/folders/12/messages?limit=50&threads=1");
  storage.setItem("ncmail.sort", "size_desc");
  storage.setItem("ncmail.pref.listLayout", "preview");
  assert.equal(openingListPath("12"), "/folders/12/messages?limit=50&sort=size_desc&preview=1");
  storage.removeItem("ncmail.sort");
  storage.setItem("ncmail.threads", "0");
  assert.equal(openingListPath("12"), "/folders/12/messages?limit=50&preview=1");
  // across accounts: never conversations
  storage.removeItem("ncmail.threads");
  assert.equal(openingListPath("unified"), "/unified/messages?limit=50");
});

test("lists, accounts and folders are kept in storage; message bodies only in memory", () => {
  reset();
  put("/accounts", [{ id: "a" }]);
  put("/accounts/a/folders", [{ id: "1" }]);
  put("/folders/1/messages?limit=50&threads=1", { items: [] });
  put("/messages/7", { id: 7 });
  put("/folders/1/messages?limit=50&before=2", { items: [] }); // a later page
  assert.deepEqual(Object.keys(storage).filter((k) => k !== "ncmail.cache.__keys").sort(),
    ["ncmail.cache./accounts", "ncmail.cache./accounts/a/folders", "ncmail.cache./folders/1/messages?limit=50&threads=1"]);
  assert.deepEqual(JSON.parse(storage.getItem("ncmail.cache.__keys")!), ["/accounts", "/accounts/a/folders", "/folders/1/messages?limit=50&threads=1"]);
  assert.deepEqual(peek("/messages/7"), { id: 7 });
});

test("what an earlier run kept is seen at once; an unreadable entry is a miss", () => {
  reset();
  storage.setItem("ncmail.cache./accounts/b/folders", JSON.stringify([{ id: "9" }]));
  assert.deepEqual(peek("/accounts/b/folders"), [{ id: "9" }]);
  storage.setItem("ncmail.cache./accounts/c/folders", "{not json");
  assert.equal(peek("/accounts/c/folders"), undefined);
  assert.equal(peek("/accounts/d/folders"), undefined);
});

test("with keeping turned off, nothing is read from or written to storage", () => {
  reset();
  storage.setItem("ncmail.persist", "0");
  assert.equal(persistEnabled(), false);
  storage.setItem("ncmail.cache./accounts/e/folders", "[]");
  assert.equal(peek("/accounts/e/folders"), undefined);
  put("/accounts/f/folders", []);
  assert.equal(storage.getItem("ncmail.cache./accounts/f/folders"), null);
  assert.deepEqual(peek("/accounts/f/folders"), []); // memory still works
  rememberView({ accountId: "a", folderId: "1" });
  assert.equal(storage.getItem("ncmail.last"), null);
  storage.setItem("ncmail.last", JSON.stringify({ accountId: "a" }));
  assert.deepEqual(lastView(), {});
  storage.removeItem("ncmail.persist");
  assert.equal(persistEnabled(), true);
});

test("at most 60 lists are kept in storage, the oldest go first", () => {
  reset();
  for (let i = 0; i < 61; i++) put(`/accounts/k${i}/folders`, i);
  const keys: string[] = JSON.parse(storage.getItem("ncmail.cache.__keys")!);
  assert.equal(keys.length, 60);
  assert.equal(keys[0], "/accounts/k1/folders");
  assert.equal(storage.getItem("ncmail.cache./accounts/k0/folders"), null);
  assert.equal(storage.getItem("ncmail.cache./accounts/k60/folders"), "60");
  // stored again: moves to the end instead of being listed twice
  put("/accounts/k1/folders", "again");
  const after: string[] = JSON.parse(storage.getItem("ncmail.cache.__keys")!);
  assert.equal(after.length, 60);
  assert.equal(after.at(-1), "/accounts/k1/folders");
});

test("at most 150 message bodies are kept in memory, the least recently stored go first", () => {
  for (let i = 0; i < 151; i++) put(`/messages/b${i}`, i);
  assert.equal(peek("/messages/b0"), undefined);
  assert.equal(peek("/messages/b1"), 1);
  assert.equal(peek("/messages/b150"), 150);
});

test("a cached value can be changed in place; nothing happens when there is none", () => {
  put("/messages/p1", { seen: false });
  patchCached<{ seen: boolean }>("/messages/p1", (m) => ({ ...m, seen: true }));
  assert.deepEqual(peek("/messages/p1"), { seen: true });
  let called = false;
  patchCached("/messages/none", (m) => { called = true; return m; });
  assert.equal(called, false);
  assert.equal(peek("/messages/none"), undefined);
});

test("the same request asked twice at once is fetched once, and what comes back is kept", async () => {
  fetched.length = 0;
  answer = () => Response.json({ id: 42 });
  const [a, b] = await Promise.all([load("/messages/42"), load("/messages/42")]);
  assert.deepEqual(a, { id: 42 });
  assert.equal(a, b);
  assert.deepEqual(fetched, ["/api/messages/42"]);
  assert.deepEqual(peek("/messages/42"), { id: 42 });
  // asked again later: fetched again
  await load("/messages/42");
  assert.equal(fetched.length, 2);
});

test("a failed request says what the server said, and can be asked again", async () => {
  answer = () => Response.json({ error: "Folder not found" }, { status: 404 });
  await assert.rejects(load("/folders/x/messages?limit=50"), /Folder not found/);
  answer = () => new Response("oops", { status: 500, statusText: "Internal Server Error" });
  await assert.rejects(load("/folders/x/messages?limit=50"), /Internal Server Error/);
  answer = () => Response.json({ items: [1] });
  assert.deepEqual(await load("/folders/x/messages?limit=50"), { items: [1] });
});

test("prefetching fetches only what isn't cached, and ignores errors", async () => {
  fetched.length = 0;
  put("/messages/have", 1);
  prefetch("/messages/have");
  answer = () => new Response("", { status: 500, statusText: "down" });
  prefetch("/messages/missing");
  await settle(); await settle();
  assert.deepEqual(fetched, ["/api/messages/missing"]);
});

test("clearing removes only the cache's own entries", () => {
  reset();
  put("/accounts", []);
  storage.setItem("ncmail.pref.theme", "dark");
  clearPersisted();
  assert.deepEqual(Object.keys(storage), ["ncmail.pref.theme"]);
});

test("the last view is remembered, and the app starts by fetching what it will show", async () => {
  reset();
  assert.deepEqual(lastView(), {});
  storage.setItem("ncmail.last", "{broken");
  assert.deepEqual(lastView(), {});
  rememberView({ accountId: "a", folderId: "5" });
  assert.deepEqual(lastView(), { accountId: "a", folderId: "5" });
  fetched.length = 0;
  answer = () => Response.json([]);
  primeLastView();
  await settle();
  assert.deepEqual(fetched, ["/api/accounts", "/api/accounts/a/folders", "/api/folders/5/messages?limit=50&threads=1"]);
  rememberView({ accountId: null, folderId: null });
  fetched.length = 0;
  primeLastView();
  await settle();
  assert.deepEqual(fetched, ["/api/accounts"]);
});
