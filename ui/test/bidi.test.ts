// Names and addresses as they are shown (ui/src/bidi.ts): no character in them turns the text around them.
import { test } from "node:test";
import assert from "node:assert/strict";
import { isolated, parseAnswer, plainAddress, plainName, shownAddr } from "../src/bidi.ts";

const RLO = "\u202e", RLM = "\u200f", ISOLATE = "\u2067";

test("an address and a file name keep no direction character; a name keeps the harmless marks", () => {
  assert.equal(plainAddress(`a${RLO}nna${RLM}@example.com`), "anna@example.com");
  assert.equal(plainAddress(`plan_${RLO}fdp.exe`), "plan_fdp.exe");
  assert.equal(plainName(`${RLO}Anna${ISOLATE} Berg`), "Anna Berg");
  assert.equal(plainName(`חנה${RLM}, משרד`), `חנה${RLM}, משרד`);
});

test("in a sentence a right-to-left name is set apart; an ordinary one is as it was", () => {
  assert.equal(isolated("Åsa Öberg"), "Åsa Öberg");
  assert.equal(isolated("חנה"), "\u2068חנה\u2069");
  assert.equal(shownAddr({ name: "Anna", address: "anna@example.com" }), "Anna <anna@example.com>");
  assert.equal(shownAddr({ name: "", address: `${RLO}anna@example.com` }), "anna@example.com");
});

test("an answer's names, addresses and file names are cleaned; the mail's own text is as it came", () => {
  const said = { fromName: `${RLO}Anna`, fromAddr: `${RLO}anna@example.com`, text: `a${RLO}b`, subject: `s${RLM}`, names: [`B${RLO}o`],
    to: [{ name: `${RLO}Cy`, address: `cy${RLM}@example.com` }], attachments: [{ idx: 1, filename: `x${RLO}fdp.exe` }], folder: { name: `F${RLO}` } };
  assert.deepEqual(parseAnswer(JSON.stringify(said)), { fromName: "Anna", fromAddr: "anna@example.com", text: `a${RLO}b`, subject: `s${RLM}`, names: ["Bo"],
    to: [{ name: "Cy", address: "cy@example.com" }], attachments: [{ idx: 1, filename: "xfdp.exe" }], folder: { name: `F${RLO}` } });
  assert.deepEqual(parseAnswer('{"a":[1,null,"x"]}'), { a: [1, null, "x"] });
});

test("escaped characters in the answer are found too", () => {
  assert.deepEqual(parseAnswer('{"address":"\\u202eanna@example.com"}'), { address: "anna@example.com" });
});
