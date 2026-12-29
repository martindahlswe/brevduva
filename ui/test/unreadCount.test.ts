import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { contrast, light, mix, rgb } from "./contrast.ts";

// The folder list is read many times a day: unread mail is shown by weight alone (a bold name and number), never by the
// accent colour, which can be any colour at any strength, and its headings are there however long the list is.
const src = new URL("../src/", import.meta.url);
const styles = readFileSync(new URL("styles.css", src), "utf8");
const bodies = (part: string) => [...styles.matchAll(/^([^{}\n]*\.nav-count[^{}\n]*)\{([^}]*)\}/gm)].filter((m) => m[1]!.includes(part)).map((m) => m[2]!);

test("the unread numbers use neither the accent colour nor a shape behind them", () => {
  const own = bodies(".nav-item.unread"), inside = bodies(".nav-count.inside");
  assert.ok(own.length >= 1 && inside.length >= 2);
  for (const body of [...own, ...inside]) assert.doesNotMatch(body, /--c-(primary|accent)|background|box-shadow/);
  assert.doesNotMatch(styles, /\.nav-item\.unread > \.icon/, "the icon is blue only in the open folder");
});

test("the headings in the folder list keep their height when the list is longer than the window", () => {
  assert.match(styles, /^\.nav-heading \{ flex: none;/m);
});

test("in every dark theme the chosen tab is lighter than its track, and its text is readable", () => {
  assert.match(styles, /\.seg button\.on \{ background: var\(--c-raised\)/);
  let seen = 0;
  for (const f of readdirSync(new URL("themes/", src)).filter((n) => n.endsWith(".css"))) {
    const css = readFileSync(new URL(`themes/${f}`, src), "utf8");
    for (const [, where, body] of css.matchAll(/([^{}]*)\{([^{}]*)\}/g)) {
      if (/color-scheme:/.test(body!)) assert.match(body!, /color-scheme: (light; --lift: 0%|dark; --lift: 17%);/, `${f}: ${where!.trim()}`);
      const text = body!.match(/--color-main-text:\s*(#[0-9a-f]{6})/i)?.[1], ground = body!.match(/--color-main-background:\s*(#[0-9a-f]{6})/i)?.[1];
      if (!text || !ground || light(rgb(text)) < light(rgb(ground))) continue;
      seen++;
      const tab = mix(rgb(text), rgb(ground), 0.17), track = mix(rgb(text), rgb(ground), 0.06);
      assert.ok(light(tab) > light(track));
      assert.ok(contrast(rgb(text), tab) >= 4.5, `${f}, ${where!.trim().split("\n").pop()}`);
    }
  }
  assert.ok(seen >= 8, `only ${seen} dark grounds were found`);
});
