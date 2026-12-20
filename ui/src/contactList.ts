/**
 * The pure parts of Contacts (Contacts.tsx): the cards and groups as the list shows them, searching and sorting names in
 * the language's order, the letter headings, the words for a field's type and a birthday, and the card the editor saves.
 * No React, no page, so the tests run it as it is (ui/test/contactList.test.ts).
 */
import { fmtLongDate } from "./format.ts";
import { N_, fmtNumber, intlLocale, lang, t, tn } from "./i18n.ts";

/** A contact as the list shows it. */
export interface Row { id: string; bookId: string; name: string; emails: string[]; phones: string[]; org: string; categories: string[]; /** the photo's fingerprint, when it has one */ photo?: string | null }
/** A group card (made here or by Apple's Contacts), with the contacts it names that were found, and how many were not. */
export interface AppleGroup { id: string; bookId: string; name: string; members: string[]; missing: number }
/** What the list is narrowed to: a group of one address book (a CATEGORIES name or an Apple group card), or a team. */
export type GroupRef = { kind: "category"; bookId: string; name: string } | { kind: "apple"; id: string } | { kind: "team"; id: string };
export interface Group { key: string; ref: GroupRef; bookId: string; name: string; members: Row[]; apple: boolean; missing: number }
export const groupKey = (g: GroupRef) => (g.kind === "category" ? `c\n${g.bookId}\n${g.name}` : `${g.kind}\n${g.id}`);
export const people = (n: number) => tn("{count} contact", "{count} contacts", n, { count: fmtNumber(n) });
export const cleanName = (s: string) => s.replace(/[\u0000-\u001f\u007f]/g, " ").replace(/\s+/g, " ").trim().slice(0, 200);
export interface Typed { type: string; value: string }
export interface Address { type: string; street: string; city: string; region: string; postcode: string; country: string }
export interface Card {
  id: string; bookId: string; readOnly: boolean; etag: string; uid: string;
  name: string; given: string; family: string; nickname: string; org: string; title: string;
  emails: Typed[]; phones: Typed[]; addresses: Address[]; urls: Typed[]; birthday: string; note: string; photo: string | null;
  categories: string[];
}
export type Fields = Omit<Card, "id" | "bookId" | "readOnly" | "etag" | "uid" | "photo">;

const TYPE_TEXT: Record<string, string> = { home: N_("Home"), work: N_("Work"), mobile: N_("Mobile"), other: N_("Other"), fax: N_("Fax"), pager: N_("Pager"), main: N_("Main"), iphone: "iPhone" };
export const typeText = (ty: string) => (TYPE_TEXT[ty] ? t(TYPE_TEXT[ty]!) : ty ? ty[0]!.toUpperCase() + ty.slice(1) : "");
export const EMAIL_TYPES = ["", "home", "work", "other"], PHONE_TYPES = ["", "mobile", "home", "work", "main", "fax", "other"], PLACE_TYPES = ["", "home", "work", "other"];
export function birthdayText(b: string): string {
  if (/^--\d{2}-\d{2}$/.test(b)) return fmtLongDate(new Date(2000, Number(b.slice(2, 4)) - 1, Number(b.slice(5, 7))), false);
  const m = b.match(/^(\d{4})-(\d{2})-(\d{2})$/);
  return m ? fmtLongDate(new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]))) : b;
}
/** The letter a contact is filed under (accents folded, so Ö is not after Z on its own unless the language says so). */
export const letterOf = (name: string) => { const c = name.trim().charAt(0).toLocaleUpperCase(); return /\p{L}/u.test(c) ? c : "#"; };
/** For searching: lower case without accents, so "emile" finds Émile. */
export const fold = (s: string) => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
/** Names in the language's order (in Swedish Å, Ä and Ö come after Z). */
let coll: { l: string; c: Intl.Collator } | null = null;
export const collator = { compare: (a: string, b: string) => {
  const l = lang();
  if (coll?.l !== l) coll = { l, c: new Intl.Collator(intlLocale() ?? [], { sensitivity: "base", numeric: true }) };
  return coll.c.compare(a, b);
} };
/** A website as a link: as written with http(s), with https added to a bare domain; null for anything else. */
export const safeUrl = (u: string) => (/^https?:\/\//i.test(u) ? u : /^[\w.-]+\.[a-z]{2,}(\/|$)/i.test(u) ? `https://${u}` : null);
/** An address on lines: street, postcode and city, region, country (empty parts left out). */
export const addressLines = (a: Address) => [a.street, [a.postcode, a.city].filter(Boolean).join(" "), a.region, a.country].filter(Boolean).join("\n");

/** The search box's words, folded: every one must be found. */
export const searchWords = (q: string) => fold(q.trim()).split(/\s+/).filter(Boolean);
/** Whether a text has every word in it (accents and case aside). */
export const hasWords = (text: string, words: string[]) => { const hay = fold(text); return words.every((w) => hay.includes(w)); };

/** Each address book's groups: the names in its cards' CATEGORIES, and its group cards (Apple's), by name. */
export function groupsOf(rows: Row[], appleGroups: AppleGroup[]): Map<string, Group[]> {
  const out = new Map<string, Group[]>();
  const add = (g: Group) => { const l = out.get(g.bookId) ?? []; l.push(g); out.set(g.bookId, l); };
  const cats = new Map<string, Row[]>();
  for (const r of rows) for (const c of r.categories) { const k = `${r.bookId}\n${c}`; const l = cats.get(k); if (l) l.push(r); else cats.set(k, [r]); }
  for (const [k, members] of cats) {
    const [bookId, name] = k.split("\n") as [string, string];
    const ref: GroupRef = { kind: "category", bookId, name };
    add({ key: groupKey(ref), ref, bookId, name, members, apple: false, missing: 0 });
  }
  const byId = new Map(rows.map((r) => [r.id, r]));
  for (const a of appleGroups) {
    const ref: GroupRef = { kind: "apple", id: a.id };
    const members = a.members.map((id) => byId.get(id)).filter((r): r is Row => !!r);
    // a member in an address book that is switched off counts as not found too
    add({ key: groupKey(ref), ref, bookId: a.bookId, name: a.name, members, apple: true, missing: a.missing + a.members.length - members.length });
  }
  for (const l of out.values()) l.sort((x, y) => collator.compare(x.name, y.name));
  return out;
}

/**
 * The contacts the list shows: a group's members (a group card's may be in other address books of its server: in a group,
 * the group decides), else the chosen address book's or everyone; those the search finds; by name.
 */
export function shownRows(rows: Row[], o: { q: string; bookFilter: string | null; group: Group | null }): Row[] {
  const words = searchWords(o.q);
  const inGroup = o.group ? new Set(o.group.members.map((r) => r.id)) : null;
  return rows
    .filter((r) => (inGroup ? inGroup.has(r.id) : !o.bookFilter || r.bookId === o.bookFilter))
    .filter((r) => hasWords(`${r.name} ${r.org} ${r.emails.join(" ")} ${r.phones.join(" ")}`, words))
    .sort((a, b) => collator.compare(a.name || a.emails[0] || "", b.name || b.emails[0] || ""));
}

/**
 * The list under its letters. Letters the sort counts as one (E and É) are one heading, so a heading never comes twice;
 * keys are unique all the same, as a repeated key made React keep rows that were no longer in the list.
 */
export function letterHeads<R extends Pick<Row, "name" | "emails">>(shown: R[]): { key: string; letter: string; rows: R[] }[] {
  const out: { key: string; letter: string; rows: R[] }[] = [];
  for (const r of shown) {
    const l = letterOf(r.name || r.emails[0] || ""), last = out.at(-1);
    if (last && collator.compare(last.letter, l) === 0) last.rows.push(r);
    else out.push({ key: `${out.length}:${l}`, letter: l, rows: [r] });
  }
  return out;
}

export const emptyAddress = (): Address => ({ type: "", street: "", city: "", region: "", postcode: "", country: "" });
/** The editor's fields for a card (or a new one, with `init`): at least one email and one phone row to fill in. */
export function fieldsOf(c?: Card, init?: Partial<Fields>): Fields {
  const f: Fields = { name: "", given: "", family: "", nickname: "", org: "", title: "", emails: [], phones: [], addresses: [], urls: [], birthday: "", note: "", categories: [], ...(c ?? {}), ...init };
  // a card with only a shown name (no first and last name): start from that name
  if (c && !f.given && !f.family && f.name && f.name !== f.org && !f.name.includes("@")) {
    const parts = f.name.split(/\s+/);
    f.given = parts.length > 1 ? parts.slice(0, -1).join(" ") : f.name; f.family = parts.length > 1 ? parts.at(-1)! : "";
  }
  return { ...f, emails: f.emails.length ? f.emails : [{ type: "", value: "" }], phones: f.phones.length ? f.phones : [{ type: "", value: "" }] };
}

/**
 * What the editor saves: the shown name follows the first and last name (else the organisation), unless the card had its
 * own that they did not make; empty email, phone and website rows left out. Null when it would have no name, email or phone.
 */
export function cardToSave(f: Fields, card?: Card): Fields | null {
  const joined = [f.given.trim(), f.family.trim()].filter(Boolean).join(" ");
  const keepOwn = card && card.name && card.name !== [card.given, card.family].filter(Boolean).join(" ") && f.given === fieldsOf(card).given && f.family === fieldsOf(card).family;
  const body = { ...f, name: keepOwn ? card!.name : joined || f.org.trim(), emails: f.emails.filter((e) => e.value.trim()), phones: f.phones.filter((p) => p.value.trim()), urls: f.urls.filter((u) => u.value.trim()) };
  return !body.name && !body.emails.length && !body.phones.length ? null : body;
}
