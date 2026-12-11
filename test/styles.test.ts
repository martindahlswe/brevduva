// A message's own simple CSS rules (src/service/inlineStyles.ts, applied to the service by scripts/styles.mjs): every change
// is found in the service, and the service so changed keeps Outlook's paragraph margins, so a signature isn't spaced out.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, mkdtempSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { STYLES } from "../scripts/styles.mjs";
import { inlineStyles } from "../src/service/inlineStyles.ts";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const src = join(root, "ncmail", "apps", "api", "src");

const OUTLOOK = `<html><head><style><!--
@font-face {font-family:"Cambria Math"; panose-1:2 4 5 3 5 4 6 3 2 4;}
p.MsoNormal, li.MsoNormal, div.MsoNormal {margin:0cm; font-size:11.0pt; font-family:"Calibri",sans-serif;}
a:link, span.MsoHyperlink {color:#0563C1;}
@media only screen and (max-width:600px) { p {margin:20px} }
body {margin:40px}
--></style></head><body><div class=WordSection1>
<p class="MsoNormal">Med vänlig hälsning<o:p></o:p></p>
<p class=MsoNormal style="color:red">Patrik</p>
<p>A paragraph of its own</p><br/></div></body></html>`;

test("every change is found in the service", () => {
  for (const r of STYLES) assert.ok(readFileSync(join(src, r.file), "utf8").replace(/\r\n/g, "\n").includes(r.from), `${r.file}: ${r.from.slice(0, 60)}`);
});

test("simple rules go into the elements, the element's own style last", () => {
  const out = inlineStyles(OUTLOOK);
  assert.match(out, /<p class="MsoNormal" style="margin:0cm;font-size:11.0pt;font-family:&quot;Calibri&quot;,sans-serif">Med/);
  assert.match(out, /style="margin:0cm;[^"]*;color:red">Patrik/);
  assert.match(out, /<p>A paragraph of its own/); // the @media rule is left out
  assert.match(out, /<div class=WordSection1>/); // no rule for it
  assert.doesNotMatch(out, /<body[^>]*style/); // body rules are left out
  assert.equal(inlineStyles("<p class=a>x</p>"), "<p class=a>x</p>");
});

test("a more specific rule wins over an earlier or plainer one", () => {
  const out = inlineStyles(`<style>.a{color:blue} p{color:green;margin:1px} p.a{color:red}</style><p class="b a">x</p><p>y</p><img class="a"/>`);
  assert.match(out, /<p class="b a" style="margin:1px;color:red">x/);
  assert.match(out, /<p style="color:green;margin:1px">y/);
  assert.match(out, /<img class="a" style="color:blue" \/>/);
});

test("the service so changed keeps the margins", async () => {
  const dir = mkdtempSync(join(root, "node_modules", ".styles-")), out = join(dir, "content.mjs");
  try {
    await build({
      entryPoints: [join(src, "content.ts")], outfile: out, bundle: true, platform: "node", format: "esm", logLevel: "silent",
      banner: { js: 'import { createRequire as __r } from "node:module"; const require = __r(import.meta.url);' },
      plugins: [{ name: "styles", setup(b) {
        b.onLoad({ filter: /api[\\/]src[\\/]content\.ts$/ }, (a) => {
          let s = readFileSync(a.path, "utf8").replace(/\r\n/g, "\n");
          for (const r of STYLES) s = s.replaceAll(r.from, r.to);
          return { contents: s, loader: "ts" };
        });
      } }],
    });
    const content = await import(out);
    assert.equal(content.SANITIZE_VERSION, 2);
    const html = content.sanitizeEmailHtml(OUTLOOK).html;
    assert.match(html, /<p style="margin:0cm;font-size:11.0pt;font-family:&quot;Calibri&quot;,sans-serif">Med vänlig hälsning<\/p>/);
    assert.doesNotMatch(html, /class=|<style/);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});
