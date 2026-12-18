// The composer's plain-text helpers and formatting choices (ui/src/plainText.ts): the parts that need no browser.
import { test } from "node:test";
import assert from "node:assert/strict";
import { findPlainSignature, fontKey, FONTS, hasFormatting, plainToHtml, plainWrittenEnd, quotePlain, replacePlainSignature, toHexColor, writtenPlain } from "../ui/src/plainText.ts";

test("quoted lines go one level deeper", () => {
  assert.equal(quotePlain("Hej\n\n> earlier\nBo"), "> Hej\n>\n>> earlier\n> Bo");
});

test("plain text becomes paragraphs, line breaks and quotes", () => {
  assert.equal(plainToHtml("Hej Bo,\nhur är läget?\n\nAnna"), "<p>Hej Bo,<br>hur är läget?</p><p>Anna</p>");
  assert.equal(plainToHtml("Svar\n\nOn Monday, Bo wrote:\n> Hej\n> >> äldre\n>\n> <b>x</b>"),
    "<p>Svar</p><p>On Monday, Bo wrote:</p><blockquote><p>Hej</p><blockquote><blockquote><p>äldre</p></blockquote></blockquote><p>&lt;b&gt;x&lt;/b&gt;</p></blockquote>");
  assert.equal(plainToHtml(""), "<p></p>");
});

test("the signature is found after its -- line, the sender's whole, else to the next blank line", () => {
  const text = "Hej\n\n-- \nAnna Berg\n\nBrevduva AB\n\nOn Monday, Bo wrote:\n> Hej";
  const known = findPlainSignature(text, "Anna Berg\n\nBrevduva AB");
  assert.deepEqual(known && text.slice(known.start, known.end), "-- \nAnna Berg\n\nBrevduva AB");
  assert.equal(findPlainSignature(text)?.signature, "Anna Berg");
  assert.equal(findPlainSignature("-- \nAnna")?.start, 0);
  assert.equal(findPlainSignature("No signature --\nhere"), null);
  assert.equal(findPlainSignature("Hej\n> -- \n> Bo"), null);
});

test("changing the sender swaps, removes or adds the plain signature", () => {
  assert.equal(replacePlainSignature("Hej\n\n-- \nAnna", "Anna", "Bo\nBrevduva", false), "Hej\n\n-- \nBo\nBrevduva");
  assert.equal(replacePlainSignature("Hej\n\n-- \nAnna\n\nOn Monday, Bo wrote:\n> x", "Anna", "", false), "Hej\n\nOn Monday, Bo wrote:\n> x");
  // none yet: added above the quote and the line introducing it, or at the end
  assert.equal(replacePlainSignature("\n\nOn Monday, Bo wrote:\n\n> x", "", "Anna", true), "\n\n-- \nAnna\n\nOn Monday, Bo wrote:\n\n> x");
  assert.equal(replacePlainSignature("Hej", "", "Anna", true), "Hej\n\n-- \nAnna");
  assert.equal(replacePlainSignature("Hej", "", "Anna", false), "Hej");
});

test("what was written is told apart from the quote, signature and forwarded message", () => {
  const t = "See the attached file\n\n-- \nAnna\n\nOn Monday, Bo wrote:\n> the attachment";
  assert.equal(writtenPlain(t).trim(), "See the attached file");
  assert.equal(writtenPlain("Hi\n> attached\nthere").trim(), "Hi\nthere");
  assert.equal(writtenPlain("FYI\n\n---------- Forwarded message ----------\nattached").trim(), "FYI");
});

test("formatting that plain text would lose is noticed", () => {
  assert.equal(hasFormatting("<p>Hej</p><blockquote><p>x</p></blockquote><div data-signature=\"true\"><p>Anna</p></div>"), false);
  for (const h of ["<p><strong>Hej</strong></p>", "<ul><li>x</li></ul>", "<p style=\"text-align: center\">x</p>", "<p><a href=\"https://x.test\">x</a></p>", "<div data-signature=\"html\"></div>"]) {
    assert.equal(hasFormatting(h), true, h);
  }
});

test("fonts are recognised however the browser writes them back", () => {
  const times = FONTS.find((f) => f.label === "Times")!.value;
  assert.equal(fontKey("\"Times New Roman\", Times, serif"), times);
  assert.equal(fontKey("Georgia,serif"), "Georgia, serif");
  assert.equal(fontKey("Comic Sans MS"), "");
  assert.equal(fontKey(null), "");
});

test("colours come back as #rrggbb", () => {
  assert.equal(toHexColor("rgb(192, 57, 43)"), "#c0392b");
  assert.equal(toHexColor("#ABC"), "#aabbcc");
  assert.equal(toHexColor("#1f5fbf"), "#1f5fbf");
  assert.equal(toHexColor("red"), null);
  assert.equal(toHexColor(""), null);
});

test("writing help works on what was written: above the signature, the quote and its line", () => {
  const sig = "Hej!\n\n-- \nMartin\n";
  assert.equal(plainWrittenEnd(sig), "Hej!\n\n".length);
  const reply = "Thanks, Thursday works.\n\nOn 8 Dec 2026, Anna wrote:\n> Shall we meet?\n";
  assert.equal(reply.slice(0, plainWrittenEnd(reply)), "Thanks, Thursday works.\n\n");
  const spaced = "\n\n\n16 dec. 2026 9:12 skrev Anna Lind:\n\n> Hi Martin,\n";
  assert.equal(spaced.slice(0, plainWrittenEnd(spaced)), "\n\n\n");
  const bare = "Yes.\n> quoted\n";
  assert.equal(bare.slice(0, plainWrittenEnd(bare)), "Yes.\n");
  assert.equal(plainWrittenEnd("Only text"), "Only text".length);
});
