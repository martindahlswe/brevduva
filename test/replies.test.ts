// Replying and forwarding (ui/src/replies.ts): the message quoted or forwarded never brings in a block the composer
// would take as your own HTML signature (shown with its pictures loaded, whatever you allowed for that sender).
import { test } from "node:test";
import assert from "node:assert/strict";
import { forwardInit, withoutSignatureMarks } from "../ui/src/replies.ts";

test("a forwarded message carries no signature mark", () => {
  // the date is written by the app's settings, kept in the window's storage
  (globalThis as any).localStorage ??= { getItem: () => null, setItem: () => {}, removeItem: () => {} };
  const html = '<p>Hi</p><div data-signature="html"><img src="https://tracker.test/p.gif"></div>';
  const m = { subject: "Offer", fromName: "Eva", fromAddr: "eva@z.test", date: "2026-12-01T09:00:00Z", html, text: "", to: [], cc: [], replyTo: [], references: [] } as any;
  const out = forwardInit(m, [], "a").html!;
  assert.ok(!/data-signature/i.test(out.replace(/data-quoted-signature/g, "")), out);
  assert.ok(out.includes("https://tracker.test/p.gif"));
});

test("signature marks are found as an HTML parser finds attributes", () => {
  for (const html of ['<div data-signature="html">', "<div DATA-SIGNATURE='html'>", "<div/data-signature=html>", '<div class="x"data-signature="html">',
    "<div\ndata-signature\n=\nhtml>", "<div data-signature>", "<div data-Signature/>"]) {
    assert.ok(!/[\s/"']data-signature(?=[\s/=>]|$)/i.test(withoutSignatureMarks(html)), html);
  }
  // text that only looks like one stays
  assert.equal(withoutSignatureMarks("<p>data-signature=html</p>"), "<p>data-signature=html</p>");
});
