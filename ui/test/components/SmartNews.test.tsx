// What's new in a conversation (ui/src/SmartPanel.tsx with newFrom, Reader's firstNewOf): offered when some messages
// were read before the new ones, asking for a summary of only those with the last read one as context.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { SmartPanel } from "../../src/SmartPanel.tsx";
import { firstNewOf } from "../../src/Reader.tsx";
import { setSmartStatus, type SmartStatus, type SummaryResult } from "../../src/smart.ts";
import { setPref } from "../../src/prefs.ts";
import { absent, mockApi, settle, show } from "./helpers.tsx";

const STATUS = { enabled: true, model: "qwen2.5-1.5b", models: [{ id: "qwen2.5-1.5b", name: "Qwen2.5 1.5B", about: "", file: "", size: 1e9, sha256: "", licence: "", page: "", downloaded: true, partial: 0 }],
  file: null, download: null, folder: "/m", freeBytes: 1e11, loaded: false } as SmartStatus;
const NEWS: SummaryResult = {
  summary: { summary: "Anna asks who books the room for the board meeting.", decisions: [], questions: ["Who books the room?"], deadlines: [], replies: ["I'll ask Bo."] },
  language: "en", cut: false, seconds: 1.2,
} as SummaryResult;
const IDS = ["1", "2", "3", "4"];

test("where What's new starts: the first unread after a read one", () => {
  assert.equal(firstNewOf([{ id: "a", seen: true }, { id: "b", seen: true }, { id: "c", seen: false }, { id: "d", seen: false }]), "c");
  assert.equal(firstNewOf([{ id: "a", seen: false }, { id: "b", seen: false }]), null, "all new: the summary is for that");
  assert.equal(firstNewOf([{ id: "a", seen: true }]), null);
});

test("What's new asks about the new messages with the last read one, and shows the answer under its own heading", async () => {
  const calls = mockApi({
    "POST /smart/jobs": (c: { body: any }) => (c.body.cachedOnly ? { job: null } : { job: { id: "j", kind: "summary", status: "done", tokens: 0, maxTokens: 1, maxSeconds: 1, result: NEWS } }),
  });
  setSmartStatus(STATUS);
  show(<SmartPanel messageIds={IDS} newFrom={2} accountId="a" accounts={[]} onCompose={() => {}} />);
  await settle();
  // what was kept is looked for: the whole conversation's summary, its tasks, and what's new
  assert.deepEqual(calls.filter((c) => c.path === "/smart/jobs").map((c) => c.body).find((b) => b.since), { kind: "summary", messageIds: ["2", "3", "4"], since: 1, cachedOnly: true });
  fireEvent.click(screen.getByRole("button", { name: /What's new/ }));
  const box = await screen.findByLabelText("New since you last read: 2 messages");
  assert.match(box.textContent ?? "", /who books the room/);
  assert.deepEqual(calls.filter((c) => c.path === "/smart/jobs").at(-1)!.body, { kind: "summary", messageIds: ["2", "3", "4"], since: 1, refresh: false });
  await waitFor(() => screen.getByRole("button", { name: /What's new again/ }));
});

test("not offered with nothing read before, all read, or summaries off", async () => {
  mockApi({ "POST /smart/jobs": { job: null } });
  setSmartStatus(STATUS);
  for (const newFrom of [0, 4]) {
    const { unmount } = show(<SmartPanel messageIds={IDS} newFrom={newFrom} accountId="a" accounts={[]} onCompose={() => {}} />);
    await settle();
    absent(screen.queryByRole("button", { name: /What's new/ }), `newFrom ${newFrom}`);
    unmount();
  }
  setPref("smartSummary", false);
  show(<SmartPanel messageIds={IDS} newFrom={2} accountId="a" accounts={[]} onCompose={() => {}} />);
  await settle();
  absent(screen.queryByRole("button", { name: /What's new/ }));
  setPref("smartSummary", true);
});
