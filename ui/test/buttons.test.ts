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
  const usual = num(css, /--btn-share: var\(--system-btn-share, (\d+)%\)/) / 100, less = num(js, /return l > 0\.3 \? "(\d+)%"/) / 100;
  const page = rgb("#ffffff"), ink = rgb("#1d1d1f"), night = rgb("#1e1e1e"), pale = rgb("#f5f5f7"), black = rgb("#000000");
  const wash = share("btn-main", "primary");
  assert.match(css, /:is\(\.nav, \.settings-nav\) \{[^}]*--btn-main-text: color-mix\(in srgb, var\(--mac-ink\)/);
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

test("macOS, KDE and GNOME: links, today's date and tags have the main button's text colour", () => {
  const css = readFileSync(new URL("themes/shared.css", src), "utf8");
  assert.match(css, /:is\(\[data-ncmail-theme="macos"\], \[data-ncmail-theme="kde"\], \[data-ncmail-theme="gnome"\]\)\) a, [^{}]*\.btn\.link[^{}]*\.tg-day\.today[^{}]*\.chip\.on[^{}]*\{ color: var\(--btn-main-text\); \}/);
});

/** The accent's share in the main button's text by the accent's lightness, where the accent is used as it is (buttonShare in themes.ts). */
function plainShare() {
  const js = readFileSync(new URL("themes.ts", src), "utf8");
  const steps = js.match(/if \(plain\) return l > ([\d.]+) \? "(\d+)%" : l > ([\d.]+) \? "(\d+)%" : l > ([\d.]+) \? "(\d+)%" : "(\d+)%"/)?.slice(1).map(Number);
  assert.ok(steps);
  return (l: number) => (l > steps[0]! ? steps[1]! : l > steps[2]! ? steps[3]! : l > steps[4]! ? steps[5]! : steps[6]!) / 100;
}

test("KDE: the main button, its edge, links and red buttons read with every accent colour Plasma offers", () => {
  const css = readFileSync(new URL("themes/kde.css", src), "utf8"), part = plainShare();
  const night = Number(css.match(/--btn-share: (\d+)%/)?.[1]) / 100, edge = Number(css.match(/--btn-main-edge: color-mix\(in srgb, var\(--btn-main-text\) (\d+)%/)?.[1]) / 100;
  assert.equal(css.match(/--system-btn-share-plain, (\d+)%/)?.[1], String(part(light(rgb("#3daee9"))) * 100)); // Breeze blue when the system says nothing
  const wash = share("btn-main", "primary"), ink = rgb("#232629"), pale = rgb("#fcfcfc");
  // Breeze blue, Plasma's own list, and a grey and a dark blue someone may pick
  for (const hex of ["#3daee9", "#e93a9a", "#e93d58", "#e9643a", "#ef973c", "#e8cb2d", "#b6e521", "#3dd425", "#00d3b8", "#b875dc", "#926ee4", "#686b6f", "#1d5fa8"]) {
    const a = rgb(hex);
    for (const bg of ["#ffffff", "#eff0f1"].map(rgb)) { // the page, the window behind the sidebar
      const text = mix(a, ink, part(light(a)));
      assert.ok(contrast(text, mix(a, bg, wash)) >= 4.5 && contrast(text, bg) >= 4.5, `${hex} in light mode: ${contrast(text, mix(a, bg, wash)).toFixed(2)}`);
      assert.ok(contrast(mix(text, bg, edge), bg) >= 2, `the edge, ${hex}: ${contrast(mix(text, bg, edge), bg).toFixed(2)}`);
    }
    for (const bg of ["#141618", "#202326"].map(rgb)) {
      const text = mix(a, pale, night);
      assert.ok(contrast(text, mix(a, bg, wash)) >= 4.5, `${hex} in dark mode: ${contrast(text, mix(a, bg, wash)).toFixed(2)}`);
    }
  }
  const red = share("btn-danger-text", "danger");
  assert.ok(contrast(mix(rgb("#ed5565"), pale, red), rgb("#292c30")) >= 4.5 && contrast(mix(rgb("#c4303f"), ink, red), rgb("#fcfcfc")) >= 4.5);
});

test("GNOME: the main button, its edge, links and red buttons read with every accent colour GNOME offers", () => {
  const css = readFileSync(new URL("themes/gnome.css", src), "utf8"), part = plainShare();
  const [, usual, less] = css.match(/--btn-share: calc\(var\(--system-btn-share-plain, (\d+)%\) - (\d+)%\)/)?.map(Number) ?? [];
  const night = Number(css.match(/--btn-share: (\d+)%/)?.[1]) / 100, edge = Number(css.match(/--btn-main-edge: color-mix\(in srgb, var\(--btn-main-text\) (\d+)%/)?.[1]) / 100;
  assert.ok(usual && less);
  assert.equal(usual, Math.round(part(light(rgb("#3584e4"))) * 100)); // Adwaita blue when the system says nothing
  const wash = share("btn-main", "primary"), ink = rgb("#313134"), white = rgb("#ffffff");
  // blue, teal, green, yellow, orange, red, pink, purple, slate, then a light and a dark one from another desktop
  for (const hex of ["#3584e4", "#2190a4", "#3a944a", "#c88800", "#ed5b00", "#e62d42", "#d56199", "#9141ac", "#6f8396", "#e8cb2d", "#1d5fa8"]) {
    const a = rgb(hex);
    for (const bg of ["#ffffff", "#ebebed"].map(rgb)) { // the page, the sidebar
      const text = mix(a, ink, part(light(a)) - less / 100), c = contrast(text, mix(a, bg, wash));
      assert.ok(c >= 4.5 && contrast(text, bg) >= 4.5, `${hex} in light mode: ${c.toFixed(2)}`);
      assert.ok(contrast(mix(text, bg, edge), bg) >= 2, `the edge, ${hex}: ${contrast(mix(text, bg, edge), bg).toFixed(2)}`);
    }
    for (const bg of ["#1d1d20", "#2a2a2e", "#2e2e32"].map(rgb)) { // the page, a card in Settings, the sidebar
      const c = contrast(mix(a, white, night), mix(a, bg, wash));
      assert.ok(c >= 4.5, `${hex} in dark mode: ${c.toFixed(2)}`);
    }
  }
  const red = share("btn-danger-text", "danger");
  for (const [d, t, bg] of [["#c01c28", "#313134", "#ebebed"], ["#ff7b63", "#ffffff", "#2e2e32"]].map((x) => x.map(rgb))) assert.ok(contrast(mix(d!, t!, red), mix(d!, bg!, 0.12)) >= 4.5);
});

test("GNOME, dark: grey text reads at 4.5:1 on the lighter cards in Settings and on the fields in them", () => {
  const css = readFileSync(new URL("themes/gnome.css", src), "utf8");
  const [, card, muted, grey] = css.match(/\.settings \.card \{ background: (#[0-9a-f]{6}); --c-muted: (#[0-9a-f]{6}); --c-hover: (#[0-9a-f]{6}); \}/) ?? [];
  assert.ok(card && muted && grey);
  assert.notEqual(card, grey); // a greyed button or a tag does not vanish into the card
  for (const bg of [rgb(card), rgb(grey), mix(rgb("#ffffff"), rgb(card), 0.1)]) assert.ok(contrast(rgb(muted), bg) >= 4.5, contrast(rgb(muted), bg).toFixed(2));
});

test("macOS, KDE and GNOME: tick boxes keep their own size, not that of a field", () => {
  for (const theme of ["macos", "kde", "gnome"]) assert.match(readFileSync(new URL(`themes/${theme}.css`, src), "utf8"), /input:is\(\[type="checkbox"\], \[type="radio"\]\) \{ height: 16px;/);
});

test("Denim and Sapphire: New message, the open folder, red text and label colours stand out on the blue sidebar", () => {
  const css = readFileSync(new URL("themes/colours.css", src), "utf8");
  for (const theme of ["denim", "sapphire"]) {
    const nav = css.match(new RegExp(`"${theme}"\\] :is\\(\\.nav, \\.settings-nav\\) \\{([^}]*)\\}`))?.[1] ?? "", own = css.match(new RegExp(`"${theme}"\\] \\.nav \\{ (--main-wash[^}]*)\\}`))?.[1] ?? "";
    const get = (n: string) => rgb(nav.match(new RegExp(`--color-${n}: (#[0-9a-f]{6})`))![1]!);
    const part = (n: string) => { const m = own.match(new RegExp(`--${n}: (\\d+)%`)); assert.ok(m, `${theme}: --${n}`); return Number(m[1]) / 100; };
    const bg = get("main-background"), accent = get("primary-element"), white = get("main-text"), muted = get("text-maxcontrast"), red = get("error");
    for (const n of ["main-wash", "main-over", "main-down", "open-wash"]) {
      const c = contrast(white, mix(accent, bg, part(n)));
      assert.ok(c >= 4.5, `${theme}, white on --${n}: ${c.toFixed(2)}`);
    }
    assert.ok(contrast(mix(accent, bg, part("open-wash")), bg) >= 1.6, `${theme}: the open folder`);
    assert.ok(contrast(muted, bg) >= 4.5, `${theme}: grey text`);
    assert.ok(contrast(red, bg) >= 4.5 && contrast(mix(red, white, share("btn-danger-text", "danger")), mix(red, bg, share("btn-danger", "danger"))) >= 4.5, `${theme}: red text`);
    // label and calendar colours: never darker than this in OKLab, whose lightness cubed is close to the luminance contrast counts with
    const least = Number(own.match(/--own-least: (\.\d+)/)?.[1]) ** 3;
    assert.ok((least + 0.05) / (light(bg) + 0.05) >= 4, `${theme}: a label's colour`);
  }
});

test("Quartz: the sidebar is lighter than the header, and the open folder and all text stand out on it", () => {
  const css = readFileSync(new URL("themes/colours.css", src), "utf8");
  const nav = css.match(/"quartz"\] :is\(\.nav, \.settings-nav\) \{([^}]*)\}/)?.[1] ?? "", page = css.match(/"quartz"\] \{([^}]*)\}/)?.[1] ?? "";
  const get = (from: string, n: string) => rgb(from.match(new RegExp(`--color-${n}: (#[0-9a-f]{6})`))![1]!);
  const bg = get(nav, "main-background"), blue = get(page, "primary-element");
  assert.match(nav, /background: var\(--c-bg\);/);
  assert.match(css, /"quartz"\] \.nav-item\.active \{ background: var\(--c-chosen\); \}/);
  const open = mix(blue, bg, Number(styles.match(/--c-chosen: color-mix\(in srgb, var\(--c-primary\) (\d+)%/)![1]) / 100);
  assert.ok(light(bg) > light(rgb(css.match(/"quartz"\] \.header \{ --color-main-background: (#[0-9a-f]{6})/)![1]!)), "lighter than the header");
  assert.ok(contrast(open, bg) >= 1.25, "the open folder");
  for (const [name, text, on] of [["text on the open folder", get(nav, "main-text"), open], ["grey text", get(nav, "text-maxcontrast"), bg], ["red text", get(page, "error"), bg]] as const) assert.ok(contrast(text, on) >= 4.5, name);
});

/** The rules for menus and windows on a dark page (themes/windows.css): for the themes that are always dark, and for those that follow the system. */
function windowRules() {
  const css = readFileSync(new URL("themes/windows.css", src), "utf8");
  const part = (from: string) => { const i = css.indexOf(from); assert.ok(i > 0, from); return css.slice(i); };
  const always = part("/* ---- always dark ---- */").split("/* ---- following the system ---- */")[0]!, system = part("/* ---- following the system ---- */");
  return { css, always, system };
}

test("the rules for menus and windows on a dark page are the same for the themes that are always dark and those that follow the system", () => {
  const { always, system } = windowRules();
  assert.match(system, /@media \(prefers-color-scheme: dark\) \{/);
  const A = ':root:is([data-ncmail-theme="dark"], [data-ncmail-theme="indigo"], [data-ncmail-theme="onyx"])', B = ':root:is(:not([data-ncmail-theme]), [data-ncmail-theme="macos"], [data-ncmail-theme="kde"], [data-ncmail-theme="gnome"])';
  const lines = (t: string, root: string) => t.split("\n").map((l) => l.trim().replace(root, "ROOT")).filter((l) => l && !l.startsWith("/*") && !l.startsWith("@media"));
  const one = lines(always, A), two = lines(system, B);
  assert.ok(one.length > 15 && one.filter((l) => l.startsWith("ROOT")).length === 4);
  assert.deepEqual(two.slice(0, one.length), one);
});

test("in dark mode, menus, dialogs and the writing window are lighter than the page, and all text in them reads at 4.5:1", () => {
  const { css, always } = windowRules();
  const [, where = "", rule = ""] = always.match(/ :is\((\.menu-pop[^{]*)\) \{([^}]*)\}/) ?? [];
  const part = (n: string) => { const m = rule.match(new RegExp(`--${n}: color-mix\\(in srgb, var\\(--[a-z-]+\\) (\\d+)%`)); assert.ok(m, n); return Number(m[1]) / 100; };
  const read = (f: string) => readFileSync(new URL(f, src), "utf8"), colours = read("themes/colours.css");
  const own = (theme: string) => colours.match(new RegExp(`:root\\[data-ncmail-theme="${theme}"\\] \\{([^}]*--color-primary-element:[^}]*)\\}`))?.[1] ?? "";
  const night = (theme: string) => read(`themes/${theme}.css`).match(/@media \(prefers-color-scheme: dark\) \{\s*:root\[data-ncmail-theme="[a-z]+"\] \{([^}]*)\}/)?.[1] ?? "";
  const both = colours.match(/"indigo"\], :root\[data-ncmail-theme="onyx"\] \{([^}]*)\}/)?.[1] ?? "";
  // with a system accent, every one a Mac, Plasma or GNOME offers
  const accents = { macos: ["#0a84ff", "#007aff", "#a550a7", "#f74f9e", "#ff5257", "#f7821b", "#ffc600", "#62ba46", "#8c8c8c"], kde: ["#3daee9", "#e93a9a", "#e93d58", "#e9643a", "#ef973c", "#e8cb2d", "#b6e521", "#3dd425", "#00d3b8", "#b875dc", "#926ee4"], gnome: ["#3584e4", "#2190a4", "#3a944a", "#c88800", "#ed5b00", "#e62d42", "#d56199", "#9141ac", "#6f8396"] } as Record<string, string[]>;
  for (const [theme, page] of [["dark", own("dark")], ["indigo", own("indigo") + both], ["onyx", own("onyx") + both], ["macos", night("macos")], ["kde", night("kde")], ["gnome", night("gnome")]] as const) {
    const get = (n: string) => { const m = page.match(new RegExp(`--color-${n}: (#[0-9a-f]{6})`)); assert.ok(m, `${theme}: ${n}`); return rgb(m[1]!); };
    const mine = css.match(new RegExp(`:root\\[data-ncmail-theme="${theme}"\\][^{]*\\{ (--window: [^}]*)\\}`))?.[1] ?? "";
    const win = rgb(mine.match(/--window: (#[0-9a-f]{6})/)![1]!), bg = get("main-background"), text = get("main-text"), red = get("error");
    const grey = mine.match(/--window-muted: (#[0-9a-f]{6})/) ? rgb(mine.match(/--window-muted: (#[0-9a-f]{6})/)![1]!) : get("text-maxcontrast");
    const amount = Number(mine.match(/--window-share: (\d+)%/)?.[1] ?? page.match(/--btn-share: (\d+)%/)?.[1] ?? 72) / 100;
    assert.ok(contrast(win, bg) >= 1.13, `${theme}: lighter than the page`);
    const pairs: [string, ReturnType<typeof rgb>, ReturnType<typeof rgb>, number][] = [
      ["text", text, win, 4.5], ["grey text", grey, win, 4.5], ["grey text on the row pointed at", grey, mix(text, win, part("c-hover")), 4.5],
      ["a red button", mix(red, text, share("btn-danger-text", "danger")), mix(red, win, part("btn-danger")), 4.5], ["a field's edge", mix(text, win, part("c-field-border")), win, 3],
    ];
    for (const blue of accents[theme]?.map(rgb) ?? [get("primary-element")]) {
      const ink = mix(blue, text, amount); // the main button's text; links have it too in the desktop looks (themes/shared.css)
      pairs.push([`the main button, ${blue}`, ink, mix(blue, win, part("btn-main")), 4.5], [`links, ${blue}`, accents[theme] ? ink : blue, win, 4.5]);
    }
    for (const [name, a, b, least] of pairs) assert.ok(contrast(a, b) >= least, `${theme}, ${name}: ${contrast(a, b).toFixed(2)}`);
  }
  // every colour worked out from the page's colour is worked out again in the window, so none of the page's is left there
  const root = styles.match(/:root, \.header, \.nav, \.settings-nav \{([\s\S]*?)\n\}/)![1]!;
  const made = [...root.matchAll(/(--(?:c|btn)-[a-z-]+): color-mix\([^;]*var\(--c-bg\)\)/g)].map((m) => m[1]!);
  assert.ok(made.length > 10);
  for (const n of made) assert.ok(rule.includes(`${n}: `), n);
  // whatever floats over the page has the page's --shadow-md or --shadow-lg; Settings is a page of its own
  for (const c of [".menu-pop", ".cols-menu", ".search-tips", ".suggest", ".preview", ".ctx-panel", ".crash-notice"]) assert.ok(where.includes(c), c);
  assert.ok(where.includes(".modal:not(.settings-modal)"));
});

test("Indigo and Onyx: the open folder and label colours stand out in the sidebar", () => {
  const css = readFileSync(new URL("themes/colours.css", src), "utf8");
  for (const theme of ["indigo", "onyx"]) {
    const nav = css.match(new RegExp(`"${theme}"\\] :is\\(\\.nav, \\.settings-nav\\) \\{([^}]*)\\}`))?.[1] ?? "";
    const get = (n: string) => rgb(nav.match(new RegExp(`--color-${n}: (#[0-9a-f]{6})`))![1]!);
    const own = css.match(new RegExp(`"${theme}"\\] \\.nav \\{ --open-wash: (\\d+)%; --own-least: (\\.\\d+); \\}`)), side = get("main-background"), shown = mix(get("main-text"), side, 0.03);
    assert.ok(own);
    assert.ok(contrast(mix(get("primary-element"), side, Number(own[1]) / 100), shown) >= 1.4, `${theme}: the open folder`);
    assert.ok((Number(own[2]) ** 3 + 0.05) / (light(shown) + 0.05) >= 4, `${theme}: a label's colour`);
  }
});

test("Onyx is plainly darker than Dark, so the two are not the same theme twice", () => {
  const css = readFileSync(new URL("themes/colours.css", src), "utf8");
  const [onyx, dark] = ["onyx", "dark"].map((t) => light(rgb(css.match(new RegExp(`"${t}"\\] \\{[^}]*--color-main-background: (#[0-9a-f]{6})`))![1]!)));
  assert.ok(onyx! < dark! * 0.8);
});

test("the theme picker shows each colour theme's real header and sidebar", () => {
  const css = readFileSync(new URL("themes/colours.css", src), "utf8"), js = readFileSync(new URL("themes.ts", src), "utf8");
  for (const theme of ["denim", "sapphire", "quartz", "indigo", "onyx"]) {
    const [, header, nav] = js.match(new RegExp(`id: "${theme}".*?header: "(#[0-9a-f]{6})", nav: "(#[0-9a-f]{6})"`)) ?? [];
    assert.equal(css.match(new RegExp(`"${theme}"\\] \\.header \\{[^}]*--color-main-background: (#[0-9a-f]{6})`))?.[1], header, `${theme}: header`);
    assert.equal(css.match(new RegExp(`"${theme}"\\] :is\\(\\.nav, \\.settings-nav\\) \\{[^}]*--color-main-background: (#[0-9a-f]{6})`))?.[1], nav, `${theme}: sidebar`);
  }
});

test("the sidebar's labels, calendars and task lists give their colour as --own, which a dark blue sidebar lightens", () => {
  assert.match(styles, /\.nav \.dot \{ background: var\(--own-shown, var\(--own\)\); \}/);
  assert.match(styles, /\.nav input\[type="checkbox"\]\[style\*="--own"\] \{ accent-color: var\(--own-shown, var\(--own\)\); \}/);
  for (const [file, n] of [["App.tsx", 1], ["Calendar.tsx", 1], ["Tasks.tsx", 2]] as const) assert.equal(readFileSync(new URL(file, src), "utf8").split('"--own": ').length - 1, n, file);
});
