// Contact details from signatures (ui/src/SignatureHint.tsx): the line under the sender, Review… with a box for each,
// Update contact saving the card with only the ticked ones, "Never for …", and nothing when the feature is off.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { changesLine, neverFor, SignatureHint, withChanges, type SignatureChange, type SignatureResult } from "../../src/SignatureHint.tsx";
import { loadSmart } from "../../src/smart.ts";
import { setPref } from "../../src/prefs.ts";
import type { Card } from "../../src/contactList.ts";
import { absent, mockApi, settle, show } from "./helpers.tsx";

const READY = { enabled: true, model: "qwen2.5-1.5b", models: [{ id: "qwen2.5-1.5b", name: "Qwen", downloaded: true }], file: null, download: null, folder: "", freeBytes: null, loaded: false };
const CHANGES: SignatureChange[] = [
  { field: "phone", type: "mobile", value: "+46 70 111 22 33", was: "" },
  { field: "title", value: "Installation manager", was: "Technician" },
];
const FOUND: SignatureResult = { contact: { id: "card-erik", name: "Erik Holm" }, changes: CHANGES };
const CARD = {
  id: "card-erik", bookId: "b", readOnly: false, etag: "\"v1\"", uid: "e1", name: "Erik Holm", given: "Erik", family: "Holm", nickname: "", org: "VVS Example AB", title: "Technician",
  emails: [{ type: "work", value: "erik@vvs-example.test" }], phones: [{ type: "work", value: "08-555 123 45" }], addresses: [], urls: [], birthday: "", note: "", photo: null, categories: [],
} as unknown as Card;
const routes = (r: SignatureResult, saved: unknown[] = []) => ({
  "GET /smart": READY,
  "POST /smart/jobs": () => ({ job: { id: "j1", kind: "signature", status: "done", tokens: 0, maxTokens: 80, maxSeconds: 30, result: r } }),
  "GET /addressbook/card": CARD,
  "PUT /addressbook/card": (c: { body: unknown }) => { saved.push(c.body); return { id: "card-erik" }; },
});

test("the line names what is new, once each", () => {
  assert.equal(changesLine(CHANGES), "mobile number and title");
  assert.equal(changesLine([CHANGES[1]!]), "title");
  assert.equal(changesLine([...CHANGES, { field: "phone", type: "work", value: "08-1", was: "" }, { field: "org", value: "X AB", was: "" }]), "mobile number, title, phone number and company");
});

test("the card with the changes: a phone added, the title replaced, the rest kept", () => {
  const b = withChanges(CARD, CHANGES)!;
  assert.deepEqual(b.phones, [{ type: "work", value: "08-555 123 45" }, { type: "mobile", value: "+46 70 111 22 33" }]);
  assert.equal(b.title, "Installation manager");
  assert.equal(b.org, "VVS Example AB");
  assert.equal(b.name, "Erik Holm");
});

test("Review… shows each change; Update contact saves only the ticked ones, with the card's version", async () => {
  const saved: any[] = [];
  const calls = mockApi(routes(FOUND, saved));
  await loadSmart();
  show(<SignatureHint messageId="7" />);
  const line = await screen.findByRole("group", { name: "New contact details" });
  assert.deepEqual(calls.find((c) => c.path === "/smart/jobs")?.body, { kind: "signature", messageIds: ["7"] });
  assert.match(line.textContent ?? "", /New in Erik's signature: mobile number and title/);
  fireEvent.click(screen.getByRole("button", { name: "Review…" }));
  assert.match(line.textContent ?? "", /Installation manager \(was: Technician\)/);
  assert.match(line.textContent ?? "", /\+46 70 111 22 33 \(new\)/);
  // the title left as it is
  fireEvent.click(screen.getAllByRole("checkbox")[1]!);
  fireEvent.click(screen.getByRole("button", { name: "Update contact" }));
  await waitFor(() => assert.equal(saved.length, 1));
  assert.equal(saved[0].etag, "\"v1\"");
  assert.equal(saved[0].title, "Technician");
  assert.deepEqual(saved[0].phones.map((p: { value: string }) => p.value), ["08-555 123 45", "+46 70 111 22 33"]);
  await waitFor(() => absent(screen.queryByRole("group", { name: "New contact details" }), "gone once updated"));
});

test("Never for a person: not offered again for them", async () => {
  mockApi(routes(FOUND));
  await loadSmart();
  const { unmount } = show(<SignatureHint messageId="8" />);
  await screen.findByRole("group", { name: "New contact details" });
  fireEvent.click(screen.getByRole("button", { name: "Review…" }));
  fireEvent.click(screen.getByRole("button", { name: "Never for Erik" }));
  assert.ok(neverFor().includes("card-erik"));
  unmount();
  show(<SignatureHint messageId="9" />);
  await settle();
  absent(screen.queryByRole("group", { name: "New contact details" }));
});

test("nothing for mail with nothing new, or when the feature is off", async () => {
  mockApi(routes({ contact: null, changes: [] }));
  await loadSmart();
  const { unmount } = show(<SignatureHint messageId="10" />);
  await settle();
  absent(screen.queryByRole("group", { name: "New contact details" }));
  unmount();

  setPref("smartSignatures", false);
  const calls = mockApi(routes({ ...FOUND, contact: { id: "card-lisa", name: "Lisa Ek" } }));
  await loadSmart();
  show(<SignatureHint messageId="11" />);
  await settle();
  absent(screen.queryByRole("group", { name: "New contact details" }));
  assert.ok(!calls.some((c) => c.path === "/smart/jobs"), "the message isn't read");
  setPref("smartSignatures", true);
});
