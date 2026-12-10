import { useEffect, useState } from "react";
import { onPrefChange } from "./prefs.ts";

/**
 * Messages follow the theme. A message is shown in the theme's own colours: its ground, its text and its links. In a dark
 * theme, the colours a message sets itself (written for white paper) are turned around too: light grounds go dark and dark
 * text goes light, keeping each colour's hue, so a newsletter keeps its look in the dark. Pictures are left as they are.
 * When that cannot be done well (text laid over a background picture, whose colours cannot be known), the message is shown
 * in its original colours, on a white sheet, as it is too whenever the reader asks for that.
 */
export interface Look { dark: boolean; bg: string; text: string; link: string; muted: string; border: string }

type RGBA = [number, number, number, number];

/** "rgb(…)", "rgba(…)" and "color(srgb …)" (what browsers give for computed colours, color-mix included) as 0–255 and alpha. */
export function parseColor(s: string): RGBA | null {
  const t = s.trim();
  let m = /^rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:\s*[,/]\s*([\d.]+)(%?))?\s*\)$/.exec(t);
  if (m) return [+m[1]!, +m[2]!, +m[3]!, m[4] === undefined ? 1 : m[5] ? +m[4] / 100 : +m[4]];
  m = /^color\(srgb\s+([\d.e-]+)\s+([\d.e-]+)\s+([\d.e-]+)(?:\s*\/\s*([\d.]+)(%?))?\s*\)$/.exec(t);
  if (m) return [+m[1]! * 255, +m[2]! * 255, +m[3]! * 255, m[4] === undefined ? 1 : m[5] ? +m[4] / 100 : +m[4]];
  return null;
}

const lin = (c: number) => { const v = c / 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
export const luminance = ([r, g, b]: RGBA | [number, number, number]) => 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
export function contrast(a: RGBA, b: RGBA) { const x = luminance(a), y = luminance(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); }

function toHsl([r, g, b]: RGBA): [number, number, number] {
  r /= 255; g /= 255; b /= 255;
  const max = Math.max(r, g, b), min = Math.min(r, g, b), l = (max + min) / 2;
  if (max === min) return [0, 0, l];
  const d = max - min, s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
  const h = max === r ? (g - b) / d + (g < b ? 6 : 0) : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return [h / 6, s, l];
}
function fromHsl(h: number, s: number, l: number, a = 1): RGBA {
  if (s === 0) return [l * 255, l * 255, l * 255, a];
  const q = l < 0.5 ? l * (1 + s) : l + s - l * s, p = 2 * l - q;
  const f = (t: number) => { t = (t + 1) % 1; return t < 1 / 6 ? p + (q - p) * 6 * t : t < 1 / 2 ? q : t < 2 / 3 ? p + (q - p) * (2 / 3 - t) * 6 : p; };
  return [f(h + 1 / 3) * 255, f(h) * 255, f(h - 1 / 3) * 255, a];
}
const css = ([r, g, b, a]: RGBA) => `rgba(${Math.round(r)}, ${Math.round(g)}, ${Math.round(b)}, ${+a.toFixed(3)})`;
/** `top` laid over `under` (both opaque in the result). */
const over = (top: RGBA, under: RGBA): RGBA => [0, 1, 2].map((i) => top[i]! * top[3] + under[i]! * (1 - top[3])).concat(1) as RGBA;

/** The theme's colours for messages, read from the page (so "Automatic" follows Nextcloud's or the system's theme too). */
export function currentLook(): Look {
  const probe = document.createElement("div");
  probe.style.display = "none";
  document.body.appendChild(probe);
  const resolve = (v: string, fallback: string) => { probe.style.color = fallback; probe.style.color = `var(${v})`; return getComputedStyle(probe).color; };
  const look = { bg: resolve("--c-bg", "#fff"), text: resolve("--c-text", "#222"), link: resolve("--c-primary", "#0b6bcb"), muted: resolve("--c-muted", "#666"), border: resolve("--c-border", "#ddd") };
  probe.remove();
  const bg = parseColor(look.bg);
  return { ...look, dark: !!bg && luminance(bg) < 0.2 };
}

/** The look now, again whenever the theme or the system's light or dark mode changes. */
export function useLook(): Look {
  const [look, setLook] = useState(currentLook);
  useEffect(() => {
    // the theme is put on <html> by a listener of the same change: read it once that has run
    const update = () => requestAnimationFrame(() => setLook((was) => { const now = currentLook(); return JSON.stringify(now) === JSON.stringify(was) ? was : now; }));
    const off = onPrefChange(update);
    const mq = window.matchMedia?.("(prefers-color-scheme: dark)");
    mq?.addEventListener?.("change", update);
    const mo = new MutationObserver(update);
    mo.observe(document.documentElement, { attributes: true, attributeFilter: ["data-ncmail-theme", "class", "data-themes"] });
    return () => { off(); mq?.removeEventListener?.("change", update); mo.disconnect(); };
  }, []);
  return look;
}

/** The style sheet of a message in the theme's colours. */
export function themedCss(l: Look) {
  return `html{color-scheme:${l.dark ? "dark" : "light"};background:${l.bg};color:${l.text}}a{color:${l.link}}blockquote{border-left-color:${l.border};color:${l.muted}}hr{border-color:${l.border}}`;
}

const SKIP = new Set(["IMG", "PICTURE", "VIDEO", "CANVAS", "SVG", "svg", "IFRAME", "OBJECT", "EMBED", "SCRIPT", "STYLE", "HEAD", "META", "LINK", "TITLE", "BR"]);

/**
 * Turns the colours a message sets itself around for a dark theme, in place. False when it cannot be done well: the
 * message is then shown in its original colours instead.
 */
export function recolor(doc: Document, l: Look): boolean {
  const win = doc.defaultView;
  const themeBg = parseColor(l.bg), themeText = parseColor(l.text);
  if (!win || !themeBg || !themeText || !doc.body) return true;
  const [, , bgL] = toHsl(themeBg);
  const darkGround = (c: RGBA): RGBA => {
    const [h, s, L] = toHsl(c);
    // white becomes the theme's ground; lighter greys and tints become a little lighter than it, keeping their hue
    return fromHsl(h, s * 0.75, Math.min(0.5, bgL + (1 - L) * 0.55), c[3]);
  };
  const lightText = (c: RGBA, under: RGBA): RGBA => {
    const [h, s, L] = toHsl(c);
    let out = fromHsl(h, s, Math.max(L, 1 - L * 0.85), c[3]);
    if (contrast(over(out, under), under) < 4.5) out = [...themeText.slice(0, 3), c[3]] as RGBA;
    return out;
  };
  const els = doc.body.getElementsByTagName("*");
  if (els.length > 6000) return false; // too much to go through quickly: as written
  const grounds = new Map<Element, RGBA>([[doc.body, themeBg]]);
  const groundOf = (el: Element | null): RGBA => { for (let e = el; e; e = e.parentElement) { const g = grounds.get(e); if (g) return g; } return themeBg; };
  const set = (el: HTMLElement, prop: string, v: string) => el.style.setProperty(prop, v, "important");
  const bodyBg = parseColor(win.getComputedStyle(doc.body).backgroundColor);
  if (bodyBg && bodyBg[3] > 0) set(doc.body, "background-color", "transparent");
  for (const el of [doc.body, ...Array.from(els)] as HTMLElement[]) {
    if (SKIP.has(el.tagName) || el.closest("svg")) continue;
    const cs = win.getComputedStyle(el);
    // text over a picture: its colours cannot be worked out, so the message keeps its own
    if (cs.backgroundImage.includes("url(") && el.textContent!.trim() && el.offsetWidth * el.offsetHeight > 2000) return false;
    let ground = groundOf(el.parentElement);
    const bg = parseColor(cs.backgroundColor);
    if (el !== doc.body && bg && bg[3] > 0.05) {
      // light grounds (white, greys, pale tints) go dark; strong colours (a brand's orange bar) stay as they are
      if (toHsl(bg)[2] > 0.62) {
        const dark = darkGround(bg);
        set(el, "background-color", css(dark));
        ground = over(dark, ground);
      } else ground = over(bg, ground);
      grounds.set(el, ground);
    }
    const fg = parseColor(cs.color);
    if (fg && el.firstChild && contrast(over(fg, ground), ground) < 4.5) set(el, "color", css(lightText(fg, ground)));
    for (const side of ["top", "right", "bottom", "left"]) {
      if (cs.getPropertyValue(`border-${side}-style`) === "none" || parseFloat(cs.getPropertyValue(`border-${side}-width`)) === 0) continue;
      const b = parseColor(cs.getPropertyValue(`border-${side}-color`));
      // a light line (drawn for white paper) would glare on a dark ground, a dark one would vanish: both are turned around
      if (b && b[3] > 0 && (toHsl(b)[2] > 0.6 || contrast(over(b, ground), ground) < 1.6)) {
        const [h, s, L] = toHsl(b);
        set(el, `border-${side}-color`, css(fromHsl(h, s, Math.min(0.62, 1 - L + 0.12), b[3])));
      }
    }
  }
  return true;
}
