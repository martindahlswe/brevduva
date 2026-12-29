// The windows for a contact and for an event: Save is off until there is something to save.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { EventEditor, type CalEvent, type CalInfo } from "../../src/Calendar.tsx";
import { ContactEditor } from "../../src/Contacts.tsx";
import { mockApi, settle, show, writes, type Routes } from "./helpers.tsx";

const save = () => screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;
const type = (name: string, value: string) => fireEvent.change(screen.getByRole("textbox", { name }), { target: { value } });

const BOOKS = [{ id: "b1", name: "People", account: "Home" }] as unknown as Parameters<typeof ContactEditor>[0]["books"];

test("a new contact: Save wakes up with the first thing written", async () => {
  const calls = mockApi({ "POST /addressbook/cards": { id: "c1" } });
  let saved = "";
  show(<ContactEditor books={BOOKS} onClose={() => {}} onSaved={(id) => { saved = id; }} />);
  assert.ok(save().disabled);
  // the picture is a plain one until there is a name to take letters from
  assert.ok(document.querySelector(".con-photo.blank"));
  type("First name", "Moa");
  assert.ok(!save().disabled);
  assert.equal(document.querySelector(".con-photo")!.textContent, "M");
  type("First name", "");
  assert.ok(save().disabled);
  type("First name", "Moa");
  fireEvent.click(save());
  await waitFor(() => assert.equal(saved, "c1"));
  assert.equal((writes(calls)[0]!.body as { bookId: string }).bookId, "b1");
});

test("a new contact made from a sender can be saved as it is", () => {
  mockApi({});
  show(<ContactEditor init={{ given: "Moa", emails: [{ type: "", value: "moa@example.com" }] }} books={BOOKS} onClose={() => {}} onSaved={() => {}} />);
  assert.ok(!save().disabled);
});

const CALENDARS = [{ id: "k1", name: "Work", account: "Home", color: "#336699" }] as unknown as CalInfo[];
const ROUTES: Routes = { "/calendar/settings": { defaultReminder: 30 }, "/integrations": {}, "/nextcloud": { connections: [] } };

test("a new event: Save wakes up with a title, not with the reminder it starts with", async () => {
  mockApi(ROUTES);
  show(<EventEditor calendars={CALENDARS} onClose={() => {}} onSaved={() => {}} />);
  await settle();
  assert.equal((screen.getByRole("combobox", { name: "Reminder" }) as HTMLSelectElement).value, "30");
  assert.ok(save().disabled);
  type("Title", "Lunch with Moa");
  assert.ok(!save().disabled);
});

test("an event there is: Save wakes up when something differs, and rests when it is as it was", async () => {
  mockApi(ROUTES);
  const event = { id: "e1", uid: "u1", calendarId: "k1", title: "Lunch", start: "2026-12-31T12:00:00Z", end: "2026-12-31T13:00:00Z", allDay: false, location: "", description: "",
    recurring: false, repeat: "none", rrule: null, reminder: 15, timeZone: "Europe/Stockholm", attendees: [], organizer: "", myStatus: null } as unknown as CalEvent;
  show(<EventEditor event={event} calendars={CALENDARS} onClose={() => {}} onSaved={() => {}} />);
  await settle();
  assert.ok(save().disabled);
  type("Title", "Late lunch");
  assert.ok(!save().disabled);
  type("Title", "Lunch");
  assert.ok(save().disabled);
});
