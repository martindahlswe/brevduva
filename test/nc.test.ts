// Nextcloud connections in the page (ui/src/nc.ts): which connection a mail account or an address belongs to, the
// parameter a request about another connection carries, asking the server once for several callers, and whether an
// address is a contact (asked once per address).
import { test } from "node:test";
import assert from "node:assert/strict";

(globalThis as any).localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
const asked: string[] = [];
let answer: (url: string) => Response = () => Response.json({});
globalThis.fetch = (async (url: string) => { asked.push(url); return answer(url); }) as typeof fetch;

const { isKnownContact, loadNc, ncAt, ncBaseUrl, ncBaseUrls, ncField, ncName, ncOfAccount, ncParam, needsRelink, refreshNc, setKnownContact, setNc } = await import("../ui/src/nc.ts");
type NcState = Parameters<typeof setNc>[0];

const main = { id: "m", label: "", baseUrl: "https://cloud.example.test", host: "cloud.example.test", user: "eva", email: "eva@example.test", main: true };
const work = { id: "w", label: "", baseUrl: "https://work.example.test/nextcloud/", host: "work.example.test", user: "eva", email: "eva@work.test", main: false };
const state: NcState = { available: true, connected: true, valid: true, user: "eva", baseUrl: main.baseUrl, connections: [main, work], accounts: { a2: "w", a3: "none", a4: "gone" } };

test("a connection that stopped working has to be made again", () => {
  assert.equal(needsRelink(state), false);
  assert.equal(needsRelink({ ...state, valid: false }), true);
  assert.equal(needsRelink({ ...state, connected: false }), true);
  assert.equal(needsRelink({ ...state, valid: null }), false); // not known
  assert.equal(needsRelink({ ...state, available: false, connected: false }), false); // no Nextcloud features at all
});

test("a connection is called by its name, else Nextcloud for the main one and its host for another", () => {
  assert.equal(ncName(main), "Nextcloud");
  assert.equal(ncName(work), "work.example.test");
  assert.equal(ncName({ ...work, label: "Jobbet" }), "Jobbet");
});

test("a mail account uses the Nextcloud it is set to, else the main one; none when set to none", () => {
  assert.equal(ncOfAccount(state, "a1"), main);
  assert.equal(ncOfAccount(state, "a2"), work);
  assert.equal(ncOfAccount(state, "a3"), null);
  assert.equal(ncOfAccount(state, "a4"), main); // the one it was set to is gone
  assert.equal(ncOfAccount(state, null), main);
  assert.equal(ncOfAccount({ ...state, connections: [] }, "a1"), null);
});

test("an address belongs to the connection it is on, under that Nextcloud's own path", () => {
  assert.equal(ncAt(state, "https://cloud.example.test/call/abc"), main);
  assert.equal(ncAt(state, "https://work.example.test/nextcloud/call/abc"), work);
  assert.equal(ncAt(state, "https://work.example.test/nextcloud"), work);
  assert.equal(ncAt(state, "https://work.example.test/nextcloud-old/call/abc"), null);
  assert.equal(ncAt(state, "https://work.example.test/call/abc"), null);
  assert.equal(ncAt(state, "http://cloud.example.test/call/abc"), null); // another origin
  assert.equal(ncAt(state, "not a url"), null);
  assert.equal(ncAt({ ...state, connections: [{ ...work, baseUrl: "::" }] }, "https://work.example.test/"), null);
});

test("a request about another connection names it; one about the main one doesn't", () => {
  assert.equal(ncParam(main), "");
  assert.equal(ncParam(null), "");
  assert.equal(ncParam(undefined, "&"), "");
  assert.equal(ncParam({ ...work, id: "w 1" }), "?nc=w%201");
  assert.equal(ncParam(work, "&"), "&nc=w");
  assert.deepEqual(ncField(main), {});
  assert.deepEqual(ncField(null), {});
  assert.deepEqual(ncField(work), { nc: "w" });
});

test("the server's answer is shared by callers asking at once, and kept", async () => {
  asked.length = 0;
  answer = () => Response.json({ available: true, connected: true, valid: true, user: "eva", baseUrl: main.baseUrl });
  const [a, b] = await Promise.all([refreshNc(), loadNc()]);
  assert.equal(a, b);
  assert.deepEqual(asked, ["/api/nextcloud"]);
  // an older server leaves out the lists
  assert.deepEqual(a.connections, []);
  assert.deepEqual(a.accounts, {});
  assert.equal(ncBaseUrl(), main.baseUrl);
  assert.deepEqual(ncBaseUrls(), [main.baseUrl]);
  await loadNc();
  assert.equal(asked.length, 1); // known: not asked again
  // offline: what was known stays
  answer = () => new Response("", { status: 502 });
  assert.equal((await refreshNc()).baseUrl, main.baseUrl);
});

test("a status the server answered with is taken as it is", () => {
  setNc(state);
  assert.deepEqual(ncBaseUrls(), [main.baseUrl, work.baseUrl]);
  setNc({ ...state, connections: undefined as any, accounts: undefined as any, baseUrl: "" });
  assert.deepEqual(ncBaseUrls(), []);
  assert.equal(ncBaseUrl(), "");
});

test("whether an address is a contact is asked once; a failed check is asked again", async () => {
  asked.length = 0;
  answer = (url) => Response.json({ known: /bo%40/i.test(url) });
  assert.equal(await isKnownContact("Bo@x.test"), true);
  assert.equal(await isKnownContact("bo@x.test"), true);
  assert.equal(await isKnownContact("cia@x.test"), false);
  assert.deepEqual(asked, ["/api/nextcloud/contacts/known?email=Bo%40x.test", "/api/nextcloud/contacts/known?email=cia%40x.test"]);
  setKnownContact("CIA@x.test"); // added from here
  assert.equal(await isKnownContact("cia@x.test"), true);
  answer = () => new Response("", { status: 500 });
  await assert.rejects(isKnownContact("dan@x.test"));
  answer = () => Response.json({ known: true });
  assert.equal(await isKnownContact("dan@x.test"), true);
  assert.equal(asked.length, 4);
});
