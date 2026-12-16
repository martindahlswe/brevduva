// Writing to a contact or a group from Contacts (ui/src/api.ts recipientOf): a card's name and address are whatever its
// address book says, so they must never add recipients of their own to the To field.
import { test } from "node:test";
import assert from "node:assert/strict";
import { parseRecipients, recipientOf } from "../ui/src/api.ts";

const addresses = (to: string) => parseRecipients(to).filter((r) => r.valid).map((r) => r.address);

test("a card's name with commas or angle brackets adds no recipient", () => {
  assert.equal(recipientOf("Bo Ek", "bo@corp.test"), "Bo Ek <bo@corp.test>");
  for (const name of ["Bob, spy@evil.test, x", "Bob; spy@evil.test", "Bob <spy@evil.test>", "\"Bob\", <spy@evil.test>"]) {
    assert.deepEqual(addresses(recipientOf(name, "bob@corp.test")), ["bob@corp.test"], name);
  }
});

test("an address that holds more than one is left out", () => {
  for (const email of ["bob@corp.test, spy@evil.test", "bob@corp.test;spy@evil.test", "bob@corp.test,x.test", "Bob <spy@evil.test>", "not an address"]) {
    assert.equal(recipientOf("Bob", email), "", email);
  }
  assert.equal(recipientOf("", " eva@corp.test "), "eva@corp.test");
});

test("a reopened draft's recipients read back as the chips they were", () => {
  const r = parseRecipients(`"Jim Johansson" <jim@example.test>, "Berg, Anna" <anna@example.test>; "Say \\"Hi\\"" <hi@example.test>, bo@example.test`);
  assert.deepEqual(r.map((x) => [x.label, x.address, x.valid]), [
    ["Jim Johansson", "jim@example.test", true],
    ["Berg, Anna", "anna@example.test", true],
    ['Say "Hi"', "hi@example.test", true],
    ["bo@example.test", "bo@example.test", true],
  ]);
});
