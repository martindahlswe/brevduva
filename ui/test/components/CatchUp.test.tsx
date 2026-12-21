// Catch up (ui/src/CatchUp.tsx): the Inbox's strip, and the view of the newest unread messages in groups.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { CatchUp, CatchUpStrip, MAX_CATCH_UP, type CatchItem } from "../../src/CatchUp.tsx";
import { absent, mockApi, show } from "./helpers.tsx";

const item = (id: string, group: CatchItem["group"], line: string, more: Partial<CatchItem> = {}): CatchItem =>
  ({ id, from: `Sender ${id}`, subject: `Subject ${id}`, group, line, suspect: false, ...more });
const ITEMS = [
  item("1", "reply", "Q1 plan review; suggests Thu 7 Jan, 14:00"),
  item("2", "fyi", "10 things about container networking"),
  item("3", "dates", "Heat pump quote valid until 15 Jan"),
  item("4", "fyi", "Your parcel is on its way", { suspect: true }),
];
const job = (result: unknown) => ({ job: { id: "j", kind: "catchup", status: "done", tokens: 0, maxTokens: 640, maxSeconds: 300, result } });

test("the strip says how many are unread and opens Catch up", () => {
  let opened = 0;
  const { rerender } = show(<CatchUpStrip unread={14} open={false} onOpen={() => opened++} />);
  screen.getByText("· 14 unread");
  fireEvent.click(screen.getByRole("button", { name: "Show" }));
  assert.equal(opened, 1);
  rerender(<CatchUpStrip unread={14} open onOpen={() => opened++} />);
  absent(screen.queryByRole("button", { name: "Show" }));
  screen.getByText("Showing");
});

test("the newest messages, in groups; a line opens its message; FYI can be marked read", async () => {
  const calls = mockApi({ "POST /smart/jobs": job({ items: ITEMS, language: "en", cut: false, seconds: 9 }) });
  const opened: string[] = [], read: string[][] = [];
  const ids = Array.from({ length: 20 }, (_, i) => String(i + 1));
  show(<CatchUp ids={ids} onOpen={(id) => opened.push(id)} onMarkRead={(l) => read.push(l)} onClose={() => {}} />);
  const reply = await screen.findByRole("group", { name: "Needs a reply" });
  // only the newest it can read are asked for, and the view says so
  assert.deepEqual(calls.find((c) => c.path === "/smart/jobs")?.body, { kind: "catchup", messageIds: ids.slice(0, MAX_CATCH_UP), refresh: false });
  screen.getByText(`· the newest ${MAX_CATCH_UP} of 20 unread`);

  within(reply).getByText("Q1 plan review; suggests Thu 7 Jan, 14:00");
  within(screen.getByRole("group", { name: "Dates" })).getByText("Heat pump quote valid until 15 Jan");
  const fyi = screen.getByRole("group", { name: "FYI" });
  within(fyi).getByText("· may be forged");
  absent(screen.queryByRole("group", { name: "Also new" }), "an empty group isn't shown");
  // the groups come in their order: needs a reply first, FYI last
  const order = screen.getAllByRole("group").map((g) => g.getAttribute("aria-label"));
  assert.deepEqual(order, ["Needs a reply", "Dates", "FYI"]);

  fireEvent.click(within(reply).getByRole("button", { name: /Sender 1/ }));
  assert.deepEqual(opened, ["1"]);
  fireEvent.click(within(fyi).getByRole("button", { name: "Mark 2 as read" }));
  assert.deepEqual(read, [["2", "4"]]);
  screen.getByText(/Made on this computer\. It can be wrong\./);
});

test("Again asks anew; a failure is said; Close closes", async () => {
  let n = 0;
  const calls = mockApi({ "POST /smart/jobs": () => (++n === 1 ? job({ items: ITEMS.slice(0, 1), language: "en", cut: false, seconds: 1 }) : { status: 503, error: "The model stopped: out of memory" }) });
  let closed = false;
  show(<CatchUp ids={["1", "2", "3"]} onOpen={() => {}} onMarkRead={() => {}} onClose={() => { closed = true; }} />);
  screen.getByText("· 3 unread");
  await screen.findByRole("group", { name: "Needs a reply" });
  fireEvent.click(screen.getByRole("button", { name: "Again" }));
  await screen.findByRole("alert");
  assert.equal(calls.filter((c) => c.path === "/smart/jobs")[1]?.body.refresh, true);
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  assert.ok(closed);
});

test("nothing to catch up on is said plainly", async () => {
  mockApi({ "POST /smart/jobs": job({ items: [], language: "", cut: false, seconds: 0 }) });
  show(<CatchUp ids={["1", "2", "3"]} onOpen={() => {}} onMarkRead={() => {}} onClose={() => {}} />);
  await screen.findByText("Nothing new to catch up on.");
  await waitFor(() => absent(screen.queryByRole("button", { name: "Stop" })));
});
