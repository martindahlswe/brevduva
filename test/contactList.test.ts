// Contacts' pure parts (ui/src/contactList.ts): groups from CATEGORIES and group cards, searching without accents, names
// in the language's order under one heading per letter, the words for types and birthdays, and the card the editor saves.
import { test } from "node:test";
import assert from "node:assert/strict";

const store = new Map<string, string>([["ncmail.pref.dateStyle", "24h"]]);
(globalThis as any).localStorage = { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => { store.set(k, v); }, removeItem: (k: string) => { store.delete(k); } };
const { setLangOverride } = await import("../ui/src/i18n.ts");
const c = await import("../ui/src/contactList.ts");
type Row = Parameters<typeof c.shownRows>[0][number];
type Card = NonNullable<Parameters<typeof c.fieldsOf>[0]>;

const row = (id: string, name: string, more: Partial<Row> = {}): Row => ({ id, bookId: "b1", name, emails: [], phones: [], org: "", categories: [], ...more });

test("groups: each address book's CATEGORIES names and its group cards, by name", () => {
  const rows = [
    row("1", "Eva", { categories: ["Team", "Board"] }), row("2", "Bo", { categories: ["team"] }),
    row("3", "Cia", { bookId: "b2", categories: ["Team"] }), row("4", "Dan", { bookId: "b2" }),
  ];
  const groups = c.groupsOf(rows, [{ id: "g1", bookId: "b2", name: "Apple group", members: ["1", "4", "gone"], missing: 2 }]);
  assert.deepEqual([...groups.keys()].sort(), ["b1", "b2"]);
  // "team" and "Team" sort as one in the language's order, but are two groups
  assert.deepEqual(groups.get("b1")!.map((g) => [g.name, g.members.map((r) => r.id)]), [["Board", ["1"]], ["Team", ["1"]], ["team", ["2"]]]);
  const b2 = groups.get("b2")!;
  assert.deepEqual(b2.map((g) => g.name), ["Apple group", "Team"]);
  const apple = b2[0]!;
  // a group card's members may be in another address book; one not found counts as missing
  assert.deepEqual([apple.apple, apple.members.map((r) => r.id), apple.missing, apple.key], [true, ["1", "4"], 3, "apple\ng1"]);
  assert.equal(b2[1]!.key, "c\nb2\nTeam");
  assert.equal(c.groupKey({ kind: "team", id: "t1" }), "team\nt1");
  assert.deepEqual(c.groupsOf([], []), new Map());
});

test("the list: a group's members or an address book's contacts, those the search finds, by name", () => {
  setLangOverride("en");
  const rows = [
    row("1", "Émile Zola", { org: "Acme" }), row("2", "", { emails: ["anna@x.test"] }), row("3", "Bo Ek", { bookId: "b2", phones: ["+46 70 123"] }),
    row("4", "bo åberg"), row("5", "Carl 10"), row("6", "Carl 9"),
  ];
  const ids = (o: Partial<Parameters<typeof c.shownRows>[1]>) => c.shownRows(rows, { q: "", bookFilter: null, group: null, ...o }).map((r) => r.id);
  assert.deepEqual(ids({}), ["2", "4", "3", "6", "5", "1"]); // the address for a contact without a name; å as a in English; numbers in order
  assert.deepEqual(ids({ bookFilter: "b2" }), ["3"]);
  assert.deepEqual(ids({ q: "emile" }), ["1"]);
  assert.deepEqual(ids({ q: "  ACME zol " }), ["1"]);
  assert.deepEqual(ids({ q: "70 123" }), ["3"]);
  assert.deepEqual(ids({ q: "anna@" }), ["2"]);
  assert.deepEqual(ids({ q: "nobody" }), []);
  const group = { key: "k", ref: { kind: "apple" as const, id: "g" }, bookId: "b1", name: "G", members: [rows[2]!, rows[0]!], apple: true, missing: 0 };
  assert.deepEqual(ids({ group, bookFilter: "b1" }), ["3", "1"]); // in a group, the group decides
  assert.deepEqual(c.searchWords("  Ärlig  Öl "), ["arlig", "ol"]);
  assert.ok(c.hasWords("Åsa Öberg <asa@x.test>", c.searchWords("asa OBERG")));
  assert.ok(c.hasWords("anything", []));
  setLangOverride(null);
});

test("letters: one heading per letter as the language sorts, accented ones with their letter", () => {
  setLangOverride("en");
  const heads = c.letterHeads([{ name: "Eva", emails: [] }, { name: "Émile", emails: [] }, { name: "", emails: ["fia@x.test"] }, { name: "42 Club", emails: [] }, { name: "", emails: [] }]);
  assert.deepEqual(heads.map((h) => [h.key, h.letter, h.rows.length]), [["0:E", "E", 2], ["1:F", "F", 1], ["2:#", "#", 2]]);
  assert.equal(c.letterOf(" ölund"), "Ö");
  assert.equal(c.letterOf("_x"), "#");
  setLangOverride("sv");
  // in Swedish Ö is a letter of its own, after Z
  const sv = c.shownRows([row("1", "Örjan"), row("2", "Zack"), row("3", "Olle")], { q: "", bookFilter: null, group: null });
  assert.deepEqual(sv.map((r) => r.name), ["Olle", "Zack", "Örjan"]);
  assert.deepEqual(c.letterHeads(sv).map((h) => h.letter), ["O", "Z", "Ö"]);
  setLangOverride(null);
});

test("types, websites, addresses, birthdays and names in words", () => {
  setLangOverride("en");
  assert.equal(c.typeText("work"), "Work");
  assert.equal(c.typeText("iphone"), "iPhone");
  assert.equal(c.typeText("summer house"), "Summer house");
  assert.equal(c.typeText(""), "");
  assert.ok(c.EMAIL_TYPES.includes("") && c.PHONE_TYPES.includes("mobile") && c.PLACE_TYPES.includes("home"));
  assert.equal(c.safeUrl("https://example.test/a"), "https://example.test/a");
  assert.equal(c.safeUrl("HTTP://example.test"), "HTTP://example.test");
  assert.equal(c.safeUrl("example.test/about"), "https://example.test/about");
  assert.equal(c.safeUrl("javascript:alert(1)"), null);
  assert.equal(c.safeUrl("not a site"), null);
  assert.equal(c.addressLines({ type: "", street: "Storgatan 1", city: "Lund", region: "", postcode: "222 22", country: "Sweden" }), "Storgatan 1\n222 22 Lund\nSweden");
  assert.equal(c.addressLines(c.emptyAddress()), "");
  assert.equal(c.birthdayText("1990-03-05"), "5 March 1990");
  assert.equal(c.birthdayText("--03-05"), "5 March"); // no year
  assert.equal(c.birthdayText("sometime"), "sometime");
  assert.equal(c.cleanName("  Board\u0000of\n  directors\t"), "Board of directors");
  assert.equal(c.cleanName("x".repeat(300)).length, 200);
  assert.equal(c.people(1), "1 contact");
  assert.equal(c.people(1234), "1,234 contacts");
  setLangOverride(null);
});

const card = (more: Partial<Card> = {}): Card => ({
  id: "c1", bookId: "b1", readOnly: false, etag: "e", uid: "u", name: "", given: "", family: "", nickname: "", org: "", title: "",
  emails: [], phones: [], addresses: [], urls: [], birthday: "", note: "", photo: null, categories: [], ...more,
});

test("the editor starts with a row to fill in for email and phone, and splits a lone shown name", () => {
  const f = c.fieldsOf();
  assert.deepEqual([f.emails, f.phones, f.name], [[{ type: "", value: "" }], [{ type: "", value: "" }], ""]);
  assert.equal(c.fieldsOf(undefined, { org: "Acme" }).org, "Acme");
  const split = c.fieldsOf(card({ name: "Anna Maria Berg" }));
  assert.deepEqual([split.given, split.family], ["Anna Maria", "Berg"]);
  assert.deepEqual([c.fieldsOf(card({ name: "Cher" })).given, c.fieldsOf(card({ name: "Cher" })).family], ["Cher", ""]);
  // not when it is the organisation or an address, or there already are first and last names
  assert.equal(c.fieldsOf(card({ name: "Acme", org: "Acme" })).given, "");
  assert.equal(c.fieldsOf(card({ name: "eva@x.test" })).given, "");
  assert.equal(c.fieldsOf(card({ name: "Eva B", given: "Eva", family: "Berg" })).family, "Berg");
  const kept = c.fieldsOf(card({ emails: [{ type: "work", value: "e@x.test" }] }));
  assert.deepEqual(kept.emails, [{ type: "work", value: "e@x.test" }]);
  assert.equal((kept as any).id, "c1"); // the card's own fields come along
});

test("what the editor saves: the name from first and last name, unless the card had its own; empty rows left out", () => {
  const f = (more: Partial<ReturnType<typeof c.fieldsOf>>) => ({ ...c.fieldsOf(), ...more });
  const saved = c.cardToSave(f({ given: " Eva ", family: "Berg", emails: [{ type: "", value: "eva@x.test" }, { type: "", value: "  " }], urls: [{ type: "", value: "" }] }))!;
  assert.equal(saved.name, "Eva Berg");
  assert.deepEqual(saved.emails, [{ type: "", value: "eva@x.test" }]);
  assert.deepEqual([saved.phones, saved.urls], [[], []]);
  assert.equal(c.cardToSave(f({ org: " Acme " }))!.name, "Acme");
  assert.equal(c.cardToSave(f({ phones: [{ type: "", value: "123" }] }))!.name, "");
  assert.equal(c.cardToSave(f({})), null); // nothing to know them by
  assert.equal(c.cardToSave(f({ emails: [{ type: "", value: " " }] })), null);
  // a card with its own shown name keeps it while the first and last name stay as they were
  const own = card({ name: "Dr. Eva Berg", given: "Eva", family: "Berg" });
  assert.equal(c.cardToSave(c.fieldsOf(own), own)!.name, "Dr. Eva Berg");
  assert.equal(c.cardToSave({ ...c.fieldsOf(own), family: "Lind" }, own)!.name, "Eva Lind");
  const plain = card({ name: "Eva Berg", given: "Eva", family: "Berg" });
  assert.equal(c.cardToSave({ ...c.fieldsOf(plain), given: "Evy" }, plain)!.name, "Evy Berg");
});
