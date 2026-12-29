import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { contrast, light, mix, rgb } from "./contrast.ts";

// Buttons are a wash of the accent colour with the accent, taken towards the text colour, as their text. A wash can turn
// out too weak to read in a theme with a light accent, so the shares in styles.css are tried on every theme's colours.
const src = new URL("../src/", import.meta.url);
const styles = readFileSync(new URL("styles.css", src), "utf8");
const share = (name: string, of: string) => {
  const m = styles.match(new RegExp(`--${name}: color-mix\\(in srgb, var\\(--c-${of}\\) (?:var\\(--btn-share, )?(\\d+)%`));
  assert.ok(m, `--${name} is not in styles.css`);
  return Number(m[1]) / 100;
};

/** Every place that sets its own accent, page and text colours: Automatic in light and dark, the colour themes, and their sidebars and headers. */
function grounds() {
  const out: { where: string; primary: string; bg: string; text: string; danger?: string }[] = [];
  for (const css of [styles, readFileSync(new URL("themes/colours.css", src), "utf8")]) {
    for (const [, where, body] of css.matchAll(/([^{}]*)\{([^{}]*)\}/g)) {
      const get = (n: string) => body!.match(new RegExp(`--color-${n}:\\s*(#[0-9a-f]{6})`, "i"))?.[1];
      const primary = get("primary-element"), bg = get("main-background"), text = get("main-text");
      if (primary && bg && text) out.push({ where: where!.trim().split("\n").pop()!, primary, bg, text, danger: get("error") });
    }
  }
  return out;
}

test("the text on every button reads at 4.5:1 or more in every colour theme", () => {
  const all = grounds();
  assert.ok(all.length >= 11, `only ${all.length} were found`);
  for (const g of all) {
    const [p, b, t] = [rgb(g.primary), rgb(g.bg), rgb(g.text)];
    const kinds: [string, number, number][] = [
      ["main button", share("btn-main-text", "primary"), share("btn-main", "primary")],
      ["button", share("btn-soft-text", "primary"), share("btn-soft", "primary")],
      ["chosen tab", share("btn-main-text", "primary"), share("c-chosen", "primary")],
    ];
    for (const [name, ink, wash] of kinds) {
      const c = contrast(mix(p, t, ink), mix(p, b, wash));
      assert.ok(c >= 4.5, `${name}, ${g.where}: ${c.toFixed(2)}`);
    }
    if (!g.danger) continue;
    const d = rgb(g.danger), c = contrast(mix(d, t, share("btn-danger-text", "danger")), mix(d, b, share("btn-danger", "danger")));
    assert.ok(c >= 4.5, `delete button, ${g.where}: ${c.toFixed(2)}`);
  }
});

test("the main button's edge stands out from the page at 2:1 or more, so it is found at a glance", () => {
  for (const g of grounds()) {
    const c = contrast(mix(rgb(g.primary), rgb(g.bg), share("btn-main-edge", "primary")), rgb(g.bg));
    assert.ok(c >= 2, `${g.where}: ${c.toFixed(2)}`);
  }
});

test("a main button with nothing to do is grey in every theme", () => {
  assert.match(styles, /^html:root \.btn\.primary:disabled \{ background: var\(--c-hover\);/m);
});

test("a label's text reads at 4.5:1 on its chip whatever colour the person picked", () => {
  const m = styles.match(/\.label-chip\.tinted \{ background: color-mix\(in srgb, var\(--label\) (\d+)%, var\(--c-bg\)\); color: color-mix\(in srgb, var\(--label\) (\d+)%, var\(--c-text\)\)/);
  assert.ok(m);
  const steps = ["00", "55", "aa", "ff"];
  const colours = steps.flatMap((r) => steps.flatMap((g) => steps.map((b) => rgb(`#${r}${g}${b}`))));
  let worst = Infinity;
  for (const g of grounds()) for (const c of colours) worst = Math.min(worst, contrast(mix(c, rgb(g.text), Number(m[2]) / 100), mix(c, rgb(g.bg), Number(m[1]) / 100)));
  assert.ok(worst >= 4.5, worst.toFixed(2));
});

test("macOS: the main button, links and the menus' highlight read with every accent colour a Mac offers", () => {
  const css = readFileSync(new URL("themes/macos.css", src), "utf8"), js = readFileSync(new URL("themes.ts", src), "utf8");
  const num = (text: string, re: RegExp) => { const m = text.match(re); assert.ok(m, String(re)); return Number(m[1]); };
  const deep = num(css, /--mac-fill: color-mix\(in srgb, var\(--system-accent, #007aff\) (\d+)%, black\)/) / 100;
  assert.equal(num(js, /textOn\(c, ([\d.]+)\)/), deep); // the text is worked out for the colour it stands on
  const usual = num(css, /--btn-share: var\(--system-btn-share, (\d+)%\)/) / 100, less = num(js, /l > 0\.3 \? "(\d+)%"/) / 100;
  const page = rgb("#ffffff"), ink = rgb("#1d1d1f"), night = rgb("#1e1e1e"), pale = rgb("#f5f5f7"), black = rgb("#000000");
  const wash = share("btn-main", "primary");
  assert.match(css, /:is\(\.nav, \.settings-nav\) \{[^}]*--btn-main-text: color-mix\(in srgb, var\(--mac-ink\)/);
  assert.match(css, /\) a, [^{}]*\.btn\.link[^{}]*\{ color: var\(--btn-main-text\); \}/);
  // blue, purple, pink, red, orange, yellow, green, graphite
  for (const hex of ["#007aff", "#a550a7", "#f74f9e", "#ff5257", "#f7821b", "#ffc600", "#62ba46", "#8c8c8c"]) {
    const a = rgb(hex), d = mix(a, black, deep), part = light(a) > 0.3 ? less : usual;
    const day = contrast(mix(d, ink, part), mix(d, page, wash)), dark = contrast(mix(a, pale, usual), mix(a, night, wash));
    assert.ok(day >= 4.5, `main button, ${hex} in light mode: ${day.toFixed(2)}`);
    assert.ok(dark >= 4.5, `main button, ${hex} in dark mode: ${dark.toFixed(2)}`);
    // links have the same text, on the page itself
    assert.ok(contrast(mix(d, ink, part), page) >= 4.5 && contrast(mix(a, pale, usual), night) >= 4.5, `a link, ${hex}`);
    // in the sidebar: the system's own shade under the same text
    const side = contrast(mix(d, ink, part), mix(a, page, wash));
    assert.ok(side >= 4.5, `New message in the sidebar, ${hex}: ${side.toFixed(2)}`);
    // (a middling red or pink takes neither white nor dark text at 4.5; it is only under the pointer)
    const on = Math.max(contrast(page, d), contrast(ink, d));
    assert.ok(on >= 4.1, `text on the menus' highlight, ${hex}: ${on.toFixed(2)}`);
  }
});
