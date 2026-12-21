// Filters in plain words (ui/src/FilterInWords.tsx): what it asks of the service, the rule shown as When and Then with
// what was left out and how much mail it would have matched, Add handing the rule to the editor, and when it is off.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { actionText, condText, FilterInWords, type DraftRule, type FilterResult } from "../../src/FilterInWords.tsx";
import { loadSmart } from "../../src/smart.ts";
import { setPref } from "../../src/prefs.ts";
import type { Folder } from "../../src/api.ts";
import { absent, mockApi, settle, show } from "./helpers.tsx";

const READY = { enabled: true, model: "qwen2.5-1.5b", models: [{ id: "qwen2.5-1.5b", name: "Qwen", downloaded: true }], file: null, download: null, folder: "", freeBytes: null, loaded: false };
const FOLDERS = [
  { id: 1, path: "INBOX", name: "Inbox", selectable: true },
  { id: 2, path: "INBOX/Bills", name: "Bills", delimiter: "/", specialUse: null, selectable: true },
] as unknown as Folder[];
const RULE: DraftRule = {
  name: "Invoice filter", match: "all",
  conditions: [{ field: "from", op: "contains", value: "kraft-example.test" }, { field: "subject", op: "contains", value: "faktura" }],
  actions: [{ type: "move", value: "INBOX/Bills" }, { type: "read", value: "" }],
};
const MADE: FilterResult = {
  rule: RULE, leftOut: ["Amounts are left out: a mail server filter can't read them."], notes: [], cut: false,
  tried: { count: 6, capped: false, textOnlyIndexed: false, items: [{ id: "9", subject: "Faktura december", fromName: "Kraft AB", fromAddr: "faktura@kraft-example.test", date: "2099-01-02T10:00:00Z" }] },
};
const routes = (made: FilterResult) => ({
  "GET /smart": READY,
  "POST /smart/jobs": () => ({ job: { id: "j1", kind: "filter", status: "done", tokens: 0, maxTokens: 360, maxSeconds: 60, result: made } }),
});
const DESCRIBED = "Put invoices from kraft-example.test in Bills, mark them read, and star the ones over 5000 kr";

test("a test and an action in words, a folder by its place in the list", () => {
  assert.equal(condText(RULE.conditions[0]!), "From contains “kraft-example.test”");
  assert.equal(actionText(RULE.actions[0]!, FOLDERS), "Move to INBOX/Bills");
  assert.equal(actionText({ type: "move", value: "" }, FOLDERS), "Move to a folder (choose it)");
  assert.equal(actionText({ type: "copy", value: RULE.actions[0]!.value }, FOLDERS), "Copy to INBOX/Bills");
  assert.equal(actionText({ type: "copy", value: "" }, FOLDERS), "Copy to a folder (choose it)");
  assert.equal(actionText({ type: "star", value: "" }, FOLDERS), "Star it");
});

test("Make the filter asks for a rule; it shows with what was left out and the mail it would have matched; Add hands it on", async () => {
  const calls = mockApi(routes(MADE));
  await loadSmart();
  const added: DraftRule[] = [];
  show(<FilterInWords accountId="a1" folders={FOLDERS} onAdd={(r) => added.push(r)} />);
  const box = await screen.findByRole("textbox", { name: "The filter, in your own words" });
  const make = screen.getByRole("button", { name: "Make the filter" }) as HTMLButtonElement;
  assert.equal(make.disabled, true, "nothing to make yet");
  fireEvent.change(box, { target: { value: DESCRIBED } });
  fireEvent.click(make);
  const understood = await screen.findByRole("group", { name: "Brevduva understood" });
  assert.deepEqual(calls.find((c) => c.path === "/smart/jobs")?.body, { kind: "filter", question: DESCRIBED, accountId: "a1" });
  const text = understood.textContent ?? "";
  assert.match(text, /From contains “kraft-example\.test”/);
  assert.match(text, /and Subject contains “faktura”/);
  assert.match(text, /Move to INBOX\/Bills · Mark as read/);
  assert.match(text, /Amounts are left out/);
  assert.match(text, /would have matched 6 messages in the last year/);
  assert.match(text, /Faktura december/);
  fireEvent.click(screen.getByRole("button", { name: "Add to my filters" }));
  assert.deepEqual(added, [RULE]);
  absent(screen.queryByRole("group", { name: "Brevduva understood" }), "gone once added");
});

test("nothing a filter can do: said, with no Add", async () => {
  mockApi(routes({ rule: null, leftOut: ["Deleting mail is left out: choose Delete it in the editor if you want that."], notes: [], tried: null, cut: false }));
  await loadSmart();
  show(<FilterInWords accountId="a1" folders={FOLDERS} onAdd={() => assert.fail("nothing to add")} />);
  fireEvent.change(await screen.findByRole("textbox", { name: "The filter, in your own words" }), { target: { value: "Delete everything from spam@x.test" } });
  fireEvent.click(screen.getByRole("button", { name: "Make the filter" }));
  await waitFor(() => screen.getByText(/No filter could be made of that/));
  screen.getByText(/Deleting mail is left out/);
  absent(screen.queryByRole("button", { name: "Add to my filters" }));
  absent(screen.queryByText(/Nothing is saved until you press Save/), "no rule, so nothing was checked or tried");
  fireEvent.click(screen.getByRole("button", { name: "Discard" }));
  absent(screen.queryByRole("group", { name: "Brevduva understood" }));
});

test("nothing when the feature is off", async () => {
  setPref("smartFilters", false);
  mockApi(routes(MADE));
  await loadSmart();
  show(<FilterInWords accountId="a1" folders={FOLDERS} onAdd={() => {}} />);
  await settle();
  absent(screen.queryByRole("region", { name: "Describe a filter" }));
  setPref("smartFilters", true);
});
