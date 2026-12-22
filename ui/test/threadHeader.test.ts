// The header above an opened conversation (threadHeader.ts): its title and who takes part.
import { test } from "node:test";
import assert from "node:assert/strict";
import { peopleInWords, threadPeople, threadTitle } from "../src/threadHeader.ts";

const from = (fromName: string, fromAddr: string) => ({ fromName, fromAddr });

test("the title: reply prefixes and a mail server's External mark go, in any order", () => {
  for (const s of ["[External] Re: Contract", "Re: [EXTERNAL] Contract", "SV: [Extern] VS: [EXT] Contract", "[External Email]: Contract", "[External]Fwd: Re[2]: Contract"])
    assert.deepEqual(threadTitle(s), { title: "Contract", external: true }, s);
  assert.deepEqual(threadTitle("Re: Contract"), { title: "Contract", external: false });
});

test("the title: other brackets and words stay, and a subject that is only prefixes isn't left empty", () => {
  for (const s of ["[Team] Contract", "External audit", "[Externals] Contract", "Contract [External]", "Regarding: Contract"])
    assert.deepEqual(threadTitle(s), { title: s, external: false }, s);
  assert.deepEqual(threadTitle("Re:"), { title: "Re:", external: false });
  assert.deepEqual(threadTitle("[External] "), { title: "", external: true });
  assert.deepEqual(threadTitle(""), { title: "", external: false });
});

test("the people: once each whatever the case of the address, a name when any message has one, you last and once", () => {
  const p = threadPeople([from("Me", "me@x.test"), from("", "ANNA@x.test"), from("Anna Lind", "anna@x.test"), from("Me", "me@alias.test"), from("Bo", "bo@x.test")], ["ME@x.test", "me@alias.test"]);
  assert.deepEqual(p.map((x) => [x.name, x.me]), [["Anna Lind", false], ["Bo", false], ["Me", true]]);
});

test("the people in words", () => {
  const words = (...names: string[]) => peopleInWords(threadPeople(names.map((n, i) => (n === "me" ? from("Me", "me@x.test") : from(n, n.includes("@") ? n : `p${i}@x.test`))), ["me@x.test"]));
  assert.equal(words("Anna Lind"), "Anna Lind");
  assert.equal(words("Anna Lind", "me"), "Anna Lind and you");
  assert.equal(words("me"), "Only you");
  assert.equal(words("Anna Lind", "Holm, Jonas", "Maria Sund", "me").replace(", and", " and"), "Anna, Jonas, Maria and you");
  assert.equal(words("Anna Lind", "Jonas Holm", "Maria Sund", "Eva Ek", "Ola By", "me").replace(", and", " and"), "Anna, Jonas, Maria, 2 others and you");
  // the same first name twice: whole names; no name: the address
  assert.equal(words("Anna Lind", "Anna Berg", "shop@x.test").replace(", and", " and"), "Anna Lind, Anna Berg and shop@x.test");
});
