// Apple's on-device model in Settings › Smart features (smart.ts AppleModel): offered only where the service says
// there can be one, chosen when ready, and when it isn't, the reason in words instead of a choice that can't work.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen } from "@testing-library/react";
import { SmartSettings } from "../../src/SmartSettings.tsx";
import { loadSmart, modelReady, type SmartStatus } from "../../src/smart.ts";
import { absent, mockApi, settle, show } from "./helpers.tsx";

const STATUS = { enabled: true, model: "qwen2.5-1.5b", models: [{ id: "qwen2.5-1.5b", name: "Qwen2.5 1.5B", about: "", file: "", size: 1e9, sha256: "", licence: "", page: "", downloaded: true, partial: 0 }],
  file: null, download: null, folder: "/m", freeBytes: 1e11, loaded: false } as SmartStatus;
const APPLE_RADIO = { name: /^Apple Intelligence \(on this Mac\)/ };
const NOT_READY = "Apple Intelligence is not ready yet: its model may still be downloading. Try again later, or choose another model in Settings › Smart features.";

test("not offered where the service says there can be none", async () => {
  mockApi({ "GET /smart": { ...STATUS, apple: null } });
  await loadSmart();
  show(<SmartSettings />);
  await settle();
  absent(screen.queryByRole("radio", APPLE_RADIO));
});

test("when ready, it can be chosen and says the mail stays on this Mac", async () => {
  const apple = { status: "available", reason: null, swedish: true } as const;
  const calls = mockApi({ "GET /smart": { ...STATUS, apple }, "PATCH /smart": { ...STATUS, model: "apple", apple } });
  await loadSmart();
  show(<SmartSettings />);
  const radio = (await screen.findByRole("radio", APPLE_RADIO)) as HTMLInputElement;
  assert.equal(radio.disabled, false);
  screen.getByText(/Your mail is not sent to Apple or anyone else/);
  absent(screen.queryByText(/doesn't write Swedish/));
  fireEvent.click(radio);
  await settle();
  assert.deepEqual(calls.find((c) => c.path === "/smart" && c.method === "PATCH")?.body, { model: "apple" });
  assert.equal(modelReady({ ...STATUS, model: "apple", apple }), true);
});

test("when not ready, it can't be chosen and says why", async () => {
  const apple = { status: "notReady", reason: NOT_READY, swedish: false } as const;
  mockApi({ "GET /smart": { ...STATUS, apple } });
  await loadSmart();
  show(<SmartSettings />);
  const radio = (await screen.findByRole("radio", APPLE_RADIO)) as HTMLInputElement;
  assert.equal(radio.disabled, true);
  screen.getByText(NOT_READY);
  assert.equal(modelReady({ ...STATUS, model: "apple", apple }), false, "chosen earlier: nothing is asked of it");
});
