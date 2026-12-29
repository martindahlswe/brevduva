// Each smart feature on or off (Settings › Smart features; smart.ts SMART_FEATURES): the switches, and a feature that
// is off showing nothing.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { SmartSettings } from "../../src/SmartSettings.tsx";
import { SmartPanel } from "../../src/SmartPanel.tsx";
import { loadSmart, setSmartStatus, SMART_FEATURES, useSmartReady, type SmartStatus } from "../../src/smart.ts";
import { getPref, setPref } from "../../src/prefs.ts";
import { absent, mockApi, settle, show } from "./helpers.tsx";

const STATUS = { enabled: true, model: "qwen2.5-1.5b", models: [{ id: "qwen2.5-1.5b", name: "Qwen2.5 1.5B", about: "", file: "", size: 1e9, sha256: "", licence: "", page: "", downloaded: true, partial: 0 }],
  file: null, download: null, folder: "/m", freeBytes: 1e11, loaded: false } as SmartStatus;

test("every feature has a switch, all on at first; one turned off is remembered, and Turn all on brings it back", async () => {
  mockApi({ "GET /smart": STATUS });
  await loadSmart();
  show(<SmartSettings />);
  for (const f of SMART_FEATURES) assert.equal((screen.getByRole("checkbox", { name: new RegExp(`^${f.name.replace(/[?()]/g, "\\$&")}`) }) as HTMLInputElement).checked, true, f.name);
  absent(screen.queryByRole("button", { name: "Turn all on" }));
  fireEvent.click(screen.getByRole("checkbox", { name: /^Catch up/ }));
  assert.equal(getPref("smartCatchUp"), false);
  fireEvent.click(await screen.findByRole("button", { name: "Turn all on" }));
  assert.equal(getPref("smartCatchUp"), true);
  await waitFor(() => absent(screen.queryByRole("button", { name: "Turn all on" })));
  // the one that runs by itself is listed apart
  screen.getByText("By itself, when you open a message");
});

test("with the smart features off there is one switch, and a model still on the computer can be deleted", async () => {
  mockApi({ "GET /smart": { ...STATUS, enabled: false } });
  await loadSmart();
  const first = show(<SmartSettings />);
  assert.equal(screen.getAllByRole("checkbox").length, 1);
  absent(screen.queryByText("What they do"));
  screen.getByRole("button", { name: /^Delete Qwen2/ });
  first.unmount();
  mockApi({ "GET /smart": { ...STATUS, enabled: false, models: STATUS.models.map((m) => ({ ...m, downloaded: false })) } });
  await loadSmart();
  show(<SmartSettings />);
  await waitFor(() => absent(screen.queryByRole("heading", { name: "Model" })));
});

test("a saved model that is no longer offered: Settings says none is ready, and another can be chosen", async () => {
  const calls = mockApi({ "GET /smart": { ...STATUS, model: "apple" }, "PATCH /smart": STATUS });
  await loadSmart();
  const Ready = () => <span>{useSmartReady() ? "ready" : "off"}</span>;
  show(<><Ready /><SmartSettings /></>);
  screen.getByText("off");
  screen.getByText(/no model is ready yet/);
  const qwen = screen.getByRole("radio", { name: /^Qwen2\.5 1\.5B/ }) as HTMLInputElement;
  assert.equal(qwen.checked, false);
  fireEvent.click(qwen);
  await screen.findByText("ready");
  assert.deepEqual(calls.filter((c) => c.method === "PATCH").map((c) => c.body), [{ model: "qwen2.5-1.5b" }]);
});

test("a conversation shows only the smart buttons that are on, and none with both off", async () => {
  const calls = mockApi({ "POST /smart/jobs": { job: null } });
  setSmartStatus(STATUS);
  setPref("smartSummary", false);
  const { unmount } = show(<SmartPanel messageIds={["1", "2"]} accountId="a" accounts={[]} onCompose={() => {}} />);
  await settle();
  absent(screen.queryByRole("button", { name: /Summarize/ }));
  screen.getByRole("button", { name: /What do I need to do\?/ });
  // what was kept is looked for only for what is on
  assert.deepEqual(calls.filter((c) => c.path === "/smart/jobs").map((c) => c.body.kind), ["actions"]);
  unmount();
  setPref("smartActions", false);
  show(<SmartPanel messageIds={["1", "2"]} accountId="a" accounts={[]} onCompose={() => {}} />);
  await settle();
  absent(screen.queryByRole("region", { name: "Smart features" }));
  absent(screen.queryByRole("button", { name: /What do I need to do\?/ }));
});

test("smart features turned on in the Settings window reach the mail window at once", async () => {
  setSmartStatus({ ...STATUS, enabled: false });
  const Ready = () => <span>{useSmartReady() ? "ready" : "off"}</span>;
  show(<Ready />);
  screen.getByText("off");
  // what the other window's Settings sends
  const other = new BroadcastChannel("brevduva.smart");
  other.postMessage(STATUS);
  await screen.findByText("ready");
  other.close();
});

test("what to do says when a message it was read from may be forged", async () => {
  setPref("smartActions", true);
  setPref("smartSummary", false);
  setSmartStatus(STATUS);
  const result = { actions: [{ task: "Pay the invoice", due: "" }], language: "en", cut: false, seconds: 1 };
  for (const suspect of [true, false]) {
    mockApi({ "POST /smart/jobs": { job: { id: "j", status: "done", result: { ...result, suspect } } }, "/tasks/lists": [] });
    const { unmount } = show(<SmartPanel messageIds={[suspect ? "11" : "12"]} accountId="a" accounts={[]} onCompose={() => {}} />);
    await screen.findByText("Pay the invoice");
    assert.equal(!!screen.queryByText(/sender of a message here may be forged/), suspect);
    unmount();
  }
});
