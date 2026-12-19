// HTML signatures (ui/src/htmlSignature.ts): the page one is shown in runs nothing and loads only pictures, HTML source
// pasted as text is taken as it was written, and someone else's signature inside quoted mail stays ordinary text.
// (Turning a signature into plain text and reading the clipboard's HTML need a page's DOM parser: not tested here.)
import { test } from "node:test";
import assert from "node:assert/strict";
import { HtmlSignature, pastedSignatureHtml, signatureDoc } from "../ui/src/htmlSignature.ts";

const clipboard = (data: Record<string, string>) => ({ getData: (type: string) => data[type] ?? "" }) as unknown as DataTransfer;

test("a signature is shown in a page that runs nothing and loads only pictures", () => {
  const doc = signatureDoc('<table><tr><td><img src="https://x.test/logo.png">Eva</td></tr></table>');
  assert.ok(doc.startsWith("<!doctype html>"));
  assert.match(doc, /content="default-src 'none'; img-src data: https: http:; style-src 'unsafe-inline'"/);
  assert.match(doc, /<base target="_blank">/);
  assert.ok(doc.endsWith('<body><table><tr><td><img src="https://x.test/logo.png">Eva</td></tr></table></body></html>'));
});

test("HTML source pasted as text is taken as written; plain text is not", () => {
  assert.equal(pastedSignatureHtml(null), null);
  const src = '<table style="color:red"><tr><td>Eva Lind</td></tr></table>';
  assert.equal(pastedSignatureHtml(clipboard({ "text/plain": `  ${src}\n` })), src);
  assert.equal(pastedSignatureHtml(clipboard({ "text/plain": "<b>not one of the tags a signature starts with</b>" })), null);
  assert.equal(pastedSignatureHtml(clipboard({ "text/plain": "<p no closing or other tag" })), null);
  assert.equal(pastedSignatureHtml(clipboard({ "text/plain": "Eva Lind\nSales" })), null);
  // simple formatting the editor keeps is left to the editor
  assert.equal(pastedSignatureHtml(clipboard({ "text/plain": "Eva", "text/html": "<p><b>Eva</b></p>" })), null);
});

test("the signature block keeps its HTML, and one inside quoted mail is not taken as yours", () => {
  const config = (HtmlSignature as any).config;
  assert.equal(config.name, "htmlSignature");
  assert.equal(config.atom, true);
  const [rule] = config.parseHTML();
  assert.equal(rule.tag, 'div[data-signature="html"]');
  const quoted = { parentElement: { closest: (s: string) => (s === "blockquote" ? {} : null) } };
  const own = { parentElement: { closest: () => null } };
  assert.equal(rule.getAttrs(quoted), false);
  assert.equal(rule.getAttrs(own), null);
  const attrs = config.addAttributes();
  assert.equal(attrs.html.rendered, false);
  assert.equal(attrs.html.parseHTML({ innerHTML: "<table></table>" }), "<table></table>");
});
