// Search by meaning (ui/src/MeaningSearch.tsx): the closest messages under a search's results, and its Settings card.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { MeaningMatches, MeaningSettings, readSoFar, type MeaningHit, type MeaningStatus } from "../../src/MeaningSearch.tsx";
import { loadSmart } from "../../src/smart.ts";
import { absent, mockApi, settle, show, writes, type Routes } from "./helpers.tsx";

const EMBED = { id: "qwen3-embedding-0.6b", name: "Qwen3 Embedding 0.6B", about: "For search by meaning.", file: "e.gguf", size: 639_150_592, sha256: "x", licence: "Apache-2.0", page: "https://huggingface.co/Qwen/x", downloaded: false, partial: 0, embeds: true };
const CHAT = { id: "qwen2.5-1.5b", name: "Qwen", about: "", file: "q.gguf", size: 1, sha256: "x", licence: "Apache-2.0", page: "https://huggingface.co/Qwen/q", downloaded: true, partial: 0, embeds: false };
const SMART = { enabled: true, model: "qwen2.5-1.5b", models: [CHAT, EMBED], file: null, download: null, folder: "", freeBytes: null, loaded: false };
const STATUS: MeaningStatus = { enabled: false, model: "qwen3-embedding-0.6b", downloaded: false, indexed: 0, total: 1200, running: false };
const HIT = { id: "7", uid: "7", subject: "Heat pump for the cottage", fromName: "Erik Holm", fromAddr: "erik@x.test", date: "2026-12-17T14:00:00Z", seen: true, flagged: false, answered: false, hasAttachments: false, folderId: "1", folderName: "Inbox", score: 0.71 } as MeaningHit;

test("how much is read, as the card says it", () => {
  assert.deepEqual(readSoFar({ ...STATUS, indexed: 300 }).pct, 25);
  assert.match(readSoFar({ ...STATUS, indexed: 300 }).text, /300 of 1,?200 messages read/);
  assert.equal(readSoFar({ ...STATUS, total: 0 }).pct, 100);
});

test("the closest messages show under the results, and one opens", async () => {
  const calls = mockApi({ "GET /accounts/a1/search/meaning": { available: true, items: [HIT] } });
  const opened: string[] = [];
  show(<MeaningMatches accountId="a1" q="heating at the summer house from:erik" onOpen={(h) => opened.push(h.id)} />);
  const sec = await screen.findByRole("region", { name: "By meaning" });
  assert.match(sec.textContent ?? "", /Heat pump for the cottage/);
  assert.match(sec.textContent ?? "", /Erik Holm · Inbox/);
  assert.equal(calls[0]!.path, `/accounts/a1/search/meaning?q=${encodeURIComponent("heating at the summer house from:erik")}`);
  fireEvent.click(screen.getByRole("button", { name: /Heat pump for the cottage/ }));
  assert.deepEqual(opened, ["7"]);
  // folded away
  fireEvent.click(screen.getByRole("button", { name: /By meaning/ }));
  absent(screen.queryByRole("button", { name: /Heat pump for the cottage/ }));
});

test("nothing when search by meaning is off or finds nothing", async () => {
  mockApi({ "GET /accounts/a1/search/meaning": { available: false, items: [] } });
  show(<MeaningMatches accountId="a1" q="heating" onOpen={() => {}} />);
  await new Promise((r) => setTimeout(r, 300)); await settle();
  absent(screen.queryByRole("region", { name: "By meaning" }));
  mockApi({ "GET /accounts/a1/search/meaning": { available: true, items: [] } });
  show(<MeaningMatches accountId="a1" q="heating" onOpen={() => {}} />);
  await new Promise((r) => setTimeout(r, 300)); await settle();
  absent(screen.queryByRole("region", { name: "By meaning" }));
});

function routes(status: MeaningStatus, more: Routes = {}): Routes {
  return {
    "GET /smart": SMART,
    "GET /smart/meaning": status,
    "PATCH /smart/meaning": (c: { body: any }) => ({ ...status, enabled: c.body.enabled }),
    "POST /smart/models/qwen3-embedding-0.6b/download": { ...SMART, download: { model: EMBED.id, status: "downloading", received: 0, total: EMBED.size } },
    ...more,
  };
}

test("the card: turned on, then its model downloaded (never chosen to answer)", async () => {
  const calls = mockApi(routes(STATUS));
  await loadSmart();
  show(<MeaningSettings />);
  const card = await screen.findByRole("region", { name: "Search by meaning" });
  fireEvent.click(screen.getByRole("checkbox", { name: /Use search by meaning/ }));
  await waitFor(() => assert.ok(writes(calls).some((c) => c.path === "/smart/meaning" && c.body.enabled === true)));
  await screen.findByText("Download the search model to start.");
  fireEvent.click(screen.getByRole("button", { name: "Download" }));
  await waitFor(() => assert.ok(writes(calls).some((c) => c.path === "/smart/models/qwen3-embedding-0.6b/download")));
  assert.ok(!writes(calls).some((c) => c.path === "/smart" && c.method === "PATCH"), "the answering model stays as it was");
  assert.ok(card);
});

test("the card: how much of the mail is read", async () => {
  mockApi(routes({ ...STATUS, enabled: true, downloaded: true, indexed: 600 }, { "GET /smart": { ...SMART, models: [CHAT, { ...EMBED, downloaded: true }] } }));
  await loadSmart();
  show(<MeaningSettings />);
  await screen.findByText(/600 of 1,?200 messages read/);
  assert.equal(screen.getByRole("progressbar", { name: "Messages read" }).getAttribute("aria-valuenow"), "50");
});

test("the card: on the battery, it says the rest waits for the charger", async () => {
  mockApi(routes({ ...STATUS, enabled: true, downloaded: true, indexed: 600, onBattery: true }, { "GET /smart": { ...SMART, models: [CHAT, { ...EMBED, downloaded: true }] } }));
  await loadSmart();
  const { unmount } = show(<MeaningSettings />);
  await screen.findByText("On battery: new mail is read, the rest when the computer is plugged in.");
  unmount();
  // all read: nothing to wait for
  mockApi(routes({ ...STATUS, enabled: true, downloaded: true, indexed: 1200, onBattery: true }, { "GET /smart": { ...SMART, models: [CHAT, { ...EMBED, downloaded: true }] } }));
  show(<MeaningSettings />);
  await screen.findByText(/All 1,?200 messages read/);
  absent(screen.queryByText(/On battery/));
});
