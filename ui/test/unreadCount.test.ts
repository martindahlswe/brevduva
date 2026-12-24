import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";

// The folder list's unread numbers are read many times a day: they stand on a grey made of the text's own colour, never
// on the accent colour, which can be any colour at any strength.
const src = new URL("../src/", import.meta.url);
const styles = readFileSync(new URL("styles.css", src), "utf8");
const bodies = (part: string) => [...styles.matchAll(/^([^{}\n]*\.nav-count[^{}\n]*)\{([^}]*)\}/gm)].filter((m) => m[1]!.includes(part)).map((m) => m[2]!);

test("the unread numbers do not use the accent colour", () => {
  const own = bodies(".nav-item.unread"), inside = bodies(".nav-count.inside");
  assert.ok(own.length >= 2 && inside.length >= 3);
  for (const body of [...own, ...inside]) assert.doesNotMatch(body, /--c-(primary|accent)/);
});

type Rgb = [number, number, number];
const rgb = (hex: string) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)) as Rgb;
const mix = (a: Rgb, b: Rgb, share: number) => a.map((v, i) => v * share + b[i]! * (1 - share)) as Rgb;
const light = (c: Rgb) => {
  const [r, g, b] = c.map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4)) as Rgb;
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a: Rgb, b: Rgb) => {
  const [hi, lo] = [light(a), light(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
};

test("the unread number is readable on its grey in every theme", () => {
  const share = Number(bodies(":not(.inside)").join().match(/background: color-mix\(in srgb, var\(--c-text\) (\d+)%, transparent\)/)?.[1]) / 100;
  assert.ok(share > 0 && share < 0.25, "a light grey of the text's colour");
  let seen = 0;
  for (const f of readdirSync(new URL("themes/", src)).filter((n) => n.endsWith(".css"))) {
    const css = readFileSync(new URL(`themes/${f}`, src), "utf8");
    for (const [, where, body] of css.matchAll(/([^{}]*)\{([^{}]*)\}/g)) {
      const text = body!.match(/--color-main-text:\s*(#[0-9a-f]{6})/i)?.[1], ground = body!.match(/--color-main-background:\s*(#[0-9a-f]{6})/i)?.[1];
      if (!text || !ground) continue;
      seen++;
      const c = contrast(rgb(text), mix(rgb(text), rgb(ground), share));
      assert.ok(c >= 4.5, `${f}, ${where!.trim().split("\n").pop()}: ${c.toFixed(1)}`);
    }
  }
  assert.ok(seen >= 8, `only ${seen} themes were found`);
});
