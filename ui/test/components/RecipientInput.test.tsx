// An address field (ui/src/RecipientInput.tsx): typed and pasted addresses become chips, people are suggested as you type,
// and chips can be removed. The field's value is the plain "a@b.c, Name <d@e.f>" string the composer sends.
import { test } from "node:test";
import assert from "node:assert/strict";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { RecipientInput } from "../../src/RecipientInput.tsx";
import { absent, mockApi, show, type Call } from "./helpers.tsx";

/** The field with its value kept, as the composer keeps it; `values` has every value it was given. */
function field(initial = "", accountId?: string) {
  const values: string[] = [];
  function Field() {
    const [v, setV] = useState(initial);
    return <RecipientInput label="To" value={v} accountId={accountId} onChange={(x) => { values.push(x); setV(x); }} />;
  }
  show(<Field />);
  return { values, input: screen.getByRole("textbox", { name: "To" }) as HTMLInputElement, last: () => values[values.length - 1] };
}
/** What a suggestion says: its lines, " | " between them. */
const said = (o: HTMLElement) => [...o.querySelectorAll(".who > span")].map((s) => s.textContent).join(" | ");
const chips = () => [...document.querySelectorAll(".rcpt-chip")].map((c) => c.textContent);

test("the value shows as chips, names where there are names; a wrong address is marked", () => {
  mockApi();
  field("anna@example.com, Bo Berg <bo@example.com>, not-an-address");
  assert.deepEqual(chips(), ["anna@example.com", "Bo Berg", "not-an-address"]);
  const bad = document.querySelectorAll(".rcpt-chip")[2]!;
  assert.ok(bad.classList.contains("invalid"));
  assert.equal(bad.getAttribute("title"), "This is not a valid address");
  assert.equal(document.querySelectorAll(".rcpt-chip")[1]!.getAttribute("title"), "bo@example.com");
});

test("a comma, a semicolon or a space after an address makes it a chip", () => {
  mockApi();
  const f = field();
  fireEvent.change(f.input, { target: { value: "anna@example.com," } });
  assert.equal(f.last(), "anna@example.com");
  fireEvent.change(f.input, { target: { value: "bo@example.com;" } });
  assert.equal(f.last(), "anna@example.com, bo@example.com");
  fireEvent.change(f.input, { target: { value: "cy@example.com " } });
  assert.equal(f.last(), "anna@example.com, bo@example.com, cy@example.com");
  assert.equal(f.input.value, "", "the box is empty for the next one");
});

test("Enter and leaving the field add what was typed; the same address twice is added once", () => {
  mockApi();
  const f = field("anna@example.com");
  fireEvent.change(f.input, { target: { value: "bo@example.com" } });
  fireEvent.keyDown(f.input, { key: "Enter" });
  assert.equal(f.last(), "anna@example.com, bo@example.com");
  fireEvent.change(f.input, { target: { value: "ANNA@example.com" } });
  fireEvent.blur(f.input);
  assert.equal(f.last(), "anna@example.com, bo@example.com");
});

test("a pasted list becomes one chip per address, quoted names with commas kept whole", () => {
  mockApi();
  const f = field();
  fireEvent.paste(f.input, { clipboardData: { getData: () => "\"Berg, Anna\" <anna@example.com>, bo@example.com\ncy@example.com" } });
  assert.equal(f.last(), "\"Berg, Anna\" <anna@example.com>, bo@example.com, cy@example.com");
  assert.deepEqual(chips(), ["Berg, Anna", "bo@example.com", "cy@example.com"]);
});

test("a chip's remove button takes it out; Backspace in the empty box takes the last one", () => {
  mockApi();
  const f = field("anna@example.com, Bo Berg <bo@example.com>, cy@example.com");
  fireEvent.click(screen.getByRole("button", { name: "Remove Bo Berg" }));
  assert.equal(f.last(), "anna@example.com, cy@example.com");
  fireEvent.keyDown(f.input, { key: "Backspace" });
  assert.equal(f.last(), "anna@example.com");
});

const PEOPLE = [{ email: "anna@example.com", name: "Anna Berg", sentTo: 4 }, { email: "andreas@example.com", name: "", sentTo: 1 }];
const GROUPS = [{ name: "Annex team", book: "Work", members: [{ name: "Cy", email: "cy@example.com" }, { name: "Di, Jr", email: "di@example.com" }], skipped: 1 }];

test("typing asks for people and groups matching it, for the account written from", async () => {
  const calls = mockApi({ "/contacts": PEOPLE, "/addressbook/groups": GROUPS });
  const f = field("", "acc1");
  fireEvent.change(f.input, { target: { value: "an" } });
  const options = await screen.findAllByRole("option");
  assert.deepEqual(options.map(said), ["Anna Berg | anna@example.com", "andreas@example.com", "Annex team | Group in Work · 2 people"]);
  // (the suggestions' pictures are asked for too: not counted here)
  assert.deepEqual(calls.map((c) => c.path).filter((p) => !p.startsWith("/addressbook/photos")).sort(), ["/addressbook/groups?q=an", "/contacts?q=an&accountId=acc1"]);
  assert.equal(options[0]!.getAttribute("aria-selected"), "true");
});

test("Arrow keys move through the suggestions and Enter takes the one marked", async () => {
  mockApi({ "/contacts": PEOPLE, "/addressbook/groups": [] });
  const f = field();
  fireEvent.change(f.input, { target: { value: "an" } });
  await screen.findAllByRole("option");
  fireEvent.keyDown(f.input, { key: "ArrowDown" });
  assert.equal(screen.getAllByRole("option")[1]!.getAttribute("aria-selected"), "true");
  fireEvent.keyDown(f.input, { key: "Enter" });
  assert.equal(f.last(), "andreas@example.com");
  absent(screen.queryByRole("listbox"));
});

test("clicking a person adds them with their name", async () => {
  mockApi({ "/contacts": PEOPLE, "/addressbook/groups": [] });
  const f = field();
  fireEvent.change(f.input, { target: { value: "an" } });
  fireEvent.click((await screen.findAllByRole("option"))[0]!);
  assert.equal(f.last(), "Anna Berg <anna@example.com>");
});

test("picking a group adds everyone in it, and says who was left out", async () => {
  mockApi({ "/contacts": [], "/addressbook/groups": GROUPS });
  const f = field();
  fireEvent.change(f.input, { target: { value: "annex" } });
  fireEvent.click(await screen.findByRole("option"));
  // the comma in a member's name would split the address, so it is taken out
  assert.equal(f.last(), "Cy <cy@example.com>, Di Jr <di@example.com>");
  await screen.findByText("1 member of Annex team has no email address and was left out.");
});

test("people already in the field are not suggested again", async () => {
  mockApi({ "/contacts": PEOPLE, "/addressbook/groups": [] });
  const f = field("anna@example.com");
  fireEvent.change(f.input, { target: { value: "an" } });
  const options = await screen.findAllByRole("option");
  assert.deepEqual(options.map(said), ["andreas@example.com"]);
});

test("Escape closes the suggestions without adding anything", async () => {
  mockApi({ "/contacts": PEOPLE, "/addressbook/groups": [] });
  const f = field();
  fireEvent.change(f.input, { target: { value: "an" } });
  await screen.findAllByRole("option");
  fireEvent.keyDown(f.input, { key: "Escape" });
  absent(screen.queryByRole("listbox"));
  assert.deepEqual(f.values, []);
});

test("an answer to an older search does not replace the newer one", async () => {
  const answers: Record<string, () => void> = {};
  mockApi({
    "/contacts": (c: Call) => new Promise((done) => { answers[c.path] = () => done([{ email: c.path.endsWith("q=a") ? "old@example.com" : "new@example.com", name: "", sentTo: 0 }]); }),
    "/addressbook/groups": [],
  });
  const f = field();
  fireEvent.change(f.input, { target: { value: "a" } });
  await waitFor(() => assert.ok(answers["/contacts?q=a"]));
  fireEvent.change(f.input, { target: { value: "ab" } });
  await waitFor(() => assert.ok(answers["/contacts?q=ab"]));
  await act(async () => { answers["/contacts?q=ab"]!(); });
  await screen.findByRole("option", { name: /new@example.com/ });
  await act(async () => { answers["/contacts?q=a"]!(); });
  assert.deepEqual(screen.getAllByRole("option").map(said), ["new@example.com"]);
});

test("a complete address typed out is added as typed, whatever is suggested for it", async () => {
  // someone else whose name is that address
  const other = { email: "someone@other.test", name: "erik@example.com", sentTo: 9 };
  for (const key of ["Enter", "Tab"]) {
    mockApi({ "/contacts": [other], "/addressbook/groups": [] });
    const f = field();
    fireEvent.change(f.input, { target: { value: "erik@example.com" } });
    const option = await screen.findByRole("option");
    assert.equal(option.getAttribute("aria-selected"), "false", "not marked");
    fireEvent.mouseEnter(option); // the list may open under the pointer
    fireEvent.keyDown(f.input, { key });
    assert.equal(f.last(), "erik@example.com", key);
    cleanup();
  }
});

test("a complete address takes its own suggestion, with the name; the arrow keys still choose another", async () => {
  const list = [{ email: "someone@other.test", name: "erik@example.com", sentTo: 9 }, { email: "erik@example.com", name: "Erik Ek", sentTo: 1 }];
  mockApi({ "/contacts": list, "/addressbook/groups": [] });
  const f = field();
  fireEvent.change(f.input, { target: { value: "Erik@example.com" } });
  const marked = async () => (await screen.findAllByRole("option")).map((o) => o.getAttribute("aria-selected"));
  assert.deepEqual(await marked(), ["false", "true"]);
  fireEvent.keyDown(f.input, { key: "Enter" });
  assert.equal(f.last(), "Erik Ek <erik@example.com>");
  cleanup();

  mockApi({ "/contacts": [list[0]!, { email: "eva@example.com", name: "Eva", sentTo: 0 }], "/addressbook/groups": [] });
  const g = field();
  fireEvent.change(g.input, { target: { value: "erik@example.com" } });
  assert.deepEqual(await marked(), ["false", "false"]);
  fireEvent.keyDown(g.input, { key: "ArrowUp" });
  assert.deepEqual(await marked(), ["false", "true"]);
  fireEvent.keyDown(g.input, { key: "Enter" });
  assert.equal(g.last(), "Eva <eva@example.com>");
});
