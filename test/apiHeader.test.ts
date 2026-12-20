// The app's header on the page's requests (ui/src/api.ts): the desktop app takes a request that changes something and
// isn't JSON (an upload, a POST with no body) only with it.
import { test } from "node:test";
import assert from "node:assert/strict";

(globalThis as any).localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
const sent: { url: string; headers: Record<string, string> }[] = [];
globalThis.fetch = (async (url: string, init?: RequestInit) => {
  sent.push({ url, headers: { ...(init?.headers as Record<string, string>) } });
  return Response.json({ ok: true });
}) as typeof fetch;

const { api, APP_HEADER } = await import("../ui/src/api.ts");

test("every request carries the app's header; only one with a body says it is JSON", async () => {
  await api("/desktop/notifications", { method: "POST" });
  await api("/prefs", { method: "PATCH", body: JSON.stringify({ a: 1 }) });
  await api("/health");
  assert.equal(APP_HEADER, "x-brevduva-app");
  assert.deepEqual(sent.map((s) => s.url), ["/api/desktop/notifications", "/api/prefs", "/api/health"]);
  assert.deepEqual(sent[0]!.headers, { "x-brevduva-app": "1" });
  assert.deepEqual(sent[1]!.headers, { "content-type": "application/json", "x-brevduva-app": "1" });
  assert.deepEqual(sent[2]!.headers, { "x-brevduva-app": "1" });
});
