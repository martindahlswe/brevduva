// Settings > Calendars and contacts > Invitations: one choice an account, saved as it is made.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import type { AccountSummary } from "../../shared/src/index.ts";
import { InvitationSettings } from "../../src/CalendarSettings.tsx";
import { absent, mockApi, show, writes } from "./helpers.tsx";

const ACCOUNTS = [{ id: "acc1", name: "Work", email: "anna@example.com" }] as AccountSummary[];
const cal = (id: string, name: string, account = "Server", readOnly = false) => ({ id, name, color: "#000", enabled: true, readOnly, account });
const LINK = { linked: true, isDefault: false, collectionId: "c1", legacy: false, baseUrl: "https://dav.example.com", username: "", calendarName: "Home", autoImport: true };
const routes = (cals: object[], link: object) => ({ "GET /calendar/calendars": cals, "GET /accounts/acc1/calendar": link,
  "PUT /accounts/acc1/calendar/collection": { ok: true }, "DELETE /accounts/acc1/calendar": { ok: true } });
const choice = async () => (await screen.findByRole("combobox", { name: "Calendar for invitations to Work" })) as HTMLSelectElement;

test("another calendar is saved as it is chosen, and Don't add stops adding", async () => {
  const calls = mockApi(routes([cal("c1", "Home"), cal("c2", "Team"), cal("c3", "Holidays", "Server", true)], LINK));
  show(<InvitationSettings accounts={ACCOUNTS} version={0} />);
  const s = await choice();
  assert.equal(s.value, "c1");
  assert.deepEqual([...s.options].map((o) => o.text), ["Add to Home", "Add to Team", "Don't add"]);
  fireEvent.change(s, { target: { value: "c2" } });
  await waitFor(() => assert.deepEqual(writes(calls).map((c) => [c.method, c.body]), [["PUT", { collectionId: "c2", autoImport: true }]]));
  await waitFor(() => assert.equal(s.disabled, false));
  fireEvent.change(s, { target: { value: "none" } });
  await waitFor(() => assert.equal(writes(calls).at(-1)?.method, "DELETE"));
});

test("an account that doesn't add them shows Don't add; two calendars of one name say whose they are", async () => {
  mockApi(routes([cal("c1", "Home", "A"), cal("c2", "Home", "B")], { ...LINK, autoImport: false }));
  show(<InvitationSettings accounts={ACCOUNTS} version={0} />);
  const s = await choice();
  assert.equal(s.value, "none");
  assert.deepEqual([...s.options].map((o) => o.text), ["Add to Home (A)", "Add to Home (B)", "Don't add"]);
});

test("a calendar set up before calendars were connected here is shown, not another one in its place", async () => {
  mockApi(routes([cal("c1", "Home")], { ...LINK, collectionId: null, legacy: true, calendarName: "Old" }));
  show(<InvitationSettings accounts={ACCOUNTS} version={0} />);
  assert.equal((await choice()).selectedOptions[0]!.text, "Add to Old");
  screen.getByText(/set up before calendars were connected here/);
  absent(screen.queryByRole("button", { name: "Save" }));
});
