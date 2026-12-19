// Message documents outside the reader (ui/src/mailDoc.ts): which attachments open in the preview, the policy a message
// body is shown under, and the page a message is printed from (in the Mac app's own window, else a hidden frame).
import { test } from "node:test";
import assert from "node:assert/strict";

const printed: { html: string; title: string }[] = [];
let refuse = false;
(globalThis as any).localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
(globalThis as any).window = {
  addEventListener: () => {},
  brevduvaDesktop: {
    onNavigate: () => {}, ready: () => {},
    printDocument: async (html: string, title: string) => { if (refuse) throw new Error("prints itself"); printed.push({ html, title }); },
  },
};
// the hidden frame the page prints from when the app doesn't
const frames: any[] = [];
(globalThis as any).document = {
  createElement: (tag: string) => ({ tag, style: {}, attrs: {} as Record<string, string>, setAttribute(k: string, v: string) { this.attrs[k] = v; } }),
  body: { appendChild: (f: unknown) => { frames.push(f); } },
};

const { canPreview, mailCsp, printMessage } = await import("../ui/src/mailDoc.ts");

test("pictures, PDFs, text, sound and video can be previewed; other files can't", () => {
  for (const type of ["image/png", "image/JPEG", "image/jpg", "image/webp", "application/pdf", "text/plain; charset=utf-8", "text/csv", "audio/mpeg", "video/mp4", " image/avif "]) {
    assert.ok(canPreview(type), type);
  }
  for (const type of ["image/svg+xml", "text/html", "application/zip", "application/pdfx", "application/octet-stream", "video/quicktime", ""]) {
    assert.ok(!canPreview(type), type);
  }
});

test("a message body loads nothing from elsewhere unless remote pictures were allowed", () => {
  assert.equal(mailCsp(false), "default-src 'none'; img-src data: ; style-src 'unsafe-inline'");
  assert.equal(mailCsp(true), "default-src 'none'; img-src data: https: http:; style-src 'unsafe-inline'");
});

const m = {
  subject: "Q1 <plan>", fromName: "Eva Lind", fromAddr: "eva@z.test", date: "2026-12-01T09:00:00Z",
  to: [{ name: "", address: "bo@z.test" }, { name: "Åsa", address: "asa@z.test" }], cc: [] as { name: string; address: string }[],
  html: null as string | null, text: "Hi & welcome",
};

test("a printed message has its header block and body, with everything escaped", () => {
  printed.length = 0;
  printMessage(m);
  assert.equal(printed.length, 1);
  const { html, title } = printed[0]!;
  assert.equal(title, "Q1 <plan>");
  assert.match(html, /<title>Q1 &lt;plan&gt;<\/title>/);
  assert.match(html, /<h1>Q1 &lt;plan&gt;<\/h1>/);
  assert.match(html, /<th>From<\/th><td>Eva Lind &lt;eva@z\.test&gt;<\/td>/);
  assert.match(html, /<th>To<\/th><td>bo@z\.test, Åsa &lt;asa@z\.test&gt;<\/td>/);
  assert.ok(!html.includes("<th>Cc</th>"), "no Cc row without Cc");
  assert.match(html, /<pre style="white-space:pre-wrap;font:inherit">Hi &amp; welcome<\/pre>/);
  assert.match(html, /content="default-src 'none'; img-src data: ; style-src 'unsafe-inline'"/);
  assert.match(html, /<html lang="en">/);
});

test("a printed message keeps its HTML body, shows Cc, and remote pictures only when allowed", () => {
  printed.length = 0;
  printMessage({ ...m, subject: "", fromName: "", html: "<p>Body</p>", cc: [{ name: "Cia", address: "cia@z.test" }] }, true);
  const { html, title } = printed[0]!;
  assert.equal(title, "Message");
  assert.match(html, /<title>Message<\/title>/);
  assert.match(html, /<h1>\(no subject\)<\/h1>/);
  assert.match(html, /<th>From<\/th><td>eva@z\.test<\/td>/);
  assert.match(html, /<th>Cc<\/th><td>Cia &lt;cia@z\.test&gt;<\/td>/);
  assert.ok(html.endsWith("</table><p>Body</p>"));
  assert.match(html, /img-src data: https: http:;/);
});

test("where the app doesn't print it, it is printed from a hidden frame where no script can run", async () => {
  refuse = true; frames.length = 0;
  printMessage(m);
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(frames.length, 1);
  const f = frames[0];
  assert.equal(f.tag, "iframe");
  assert.equal(f.attrs.sandbox, "allow-same-origin allow-modals");
  assert.match(f.srcdoc, /<h1>Q1 &lt;plan&gt;<\/h1>/);
  assert.match(f.style.cssText, /width:0;height:0/);
  refuse = false;
});
