/**
 * Writing plain text, and the composer's formatting choices.
 *
 * A message written as plain text is sent as text/plain only: what is typed, line for line. Quoted mail is "> " lines,
 * and the signature follows a "-- " line (the usual separator, which mail programs recognise). Switching to rich text
 * turns those back into a quote and a signature block.
 *
 * Everything here but htmlToPlainText is plain string work, so it is tested without a browser (ui/test/composer.test.ts).
 */

import { N_, t as tr } from "./i18n.ts";

/** The line before a signature in plain text (RFC 3676: dash, dash, space). */
export const SIG_LINE = "-- ";
const FORWARDED = N_("---------- Forwarded message ----------");
/** The forwarded message's first line, in English or the app's language (a forward written in Swedish says it in Swedish). */
export const isForwardedLine = (l: string) => l === FORWARDED || l === tr(FORWARDED);

const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]!));
const lf = (s: string) => s.replace(/\r\n?/g, "\n");

/** Each line quoted one level deeper: "> line", ">" for an empty one, ">>" for one already quoted. */
export const quotePlain = (text: string) => lf(text).split("\n").map((l) => (l === "" ? ">" : l.startsWith(">") ? `>${l}` : `> ${l}`)).join("\n");

/** Plain text as simple HTML: paragraphs at blank lines, <br> at line ends, "> " lines as a quote (nested as deep as they go). */
export function plainToHtml(text: string): string {
  const lines = lf(text).split("\n");
  let out = "";
  for (let i = 0; i < lines.length;) {
    const quoted = lines[i]!.startsWith(">");
    let j = i;
    while (j < lines.length && lines[j]!.startsWith(">") === quoted) j++;
    const run = lines.slice(i, j);
    if (quoted) out += `<blockquote>${plainToHtml(run.map((l) => l.replace(/^> ?/, "")).join("\n"))}</blockquote>`;
    else out += run.join("\n").split(/\n{2,}/).filter((p) => p.trim()).map((p) => `<p>${esc(p.replace(/^\n+|\n+$/g, "")).replace(/\n/g, "<br>")}</p>`).join("");
    i = j;
  }
  return out || "<p></p>";
}

/**
 * Where the signature is in plain text: from its "-- " line to the end of `known` (the sender's signature, when it is
 * there unchanged), else to the next blank line. Only outside quoted lines.
 */
export function findPlainSignature(text: string, known = ""): { start: number; end: number; signature: string } | null {
  const t = lf(text);
  const at = t.startsWith(`${SIG_LINE}\n`) ? 0 : t.indexOf(`\n${SIG_LINE}\n`) + 1;
  if (at === 0 && !t.startsWith(`${SIG_LINE}\n`)) return null;
  const from = at + SIG_LINE.length + 1;
  const k = lf(known).trim();
  if (k && t.startsWith(k, from)) return { start: at, end: from + k.length, signature: k };
  const blank = t.indexOf("\n\n", from);
  const end = blank < 0 ? t.length : blank;
  return { start: at, end, signature: t.slice(from, end).trim() };
}

/** Where a signature goes when there is none: above the quoted or forwarded message (and the line introducing it), else at the end. */
function signatureSpot(t: string): number {
  const lines = t.split("\n");
  let q = lines.findIndex((l) => l.startsWith(">") || isForwardedLine(l));
  if (q < 0) return -1;
  if (lines[q]!.startsWith(">")) {
    // back over blank lines to the paragraph introducing the quote ("On …, Anna wrote:")
    let k = q - 1;
    while (k >= 0 && lines[k]!.trim() === "") k--;
    while (k > 0 && lines[k - 1]!.trim() !== "") k--;
    if (k >= 0) q = k;
  }
  return lines.slice(0, q).join("\n").length + (q > 0 ? 1 : 0);
}

/**
 * The plain-text signature swapped for another sender's: replaced where it is, removed when `next` is empty, and added
 * when there is none only if asked to (as the rich editor does).
 */
export function replacePlainSignature(text: string, prev: string, next: string, insertIfMissing: boolean): string {
  const t = lf(text);
  const n = lf(next).trim();
  const found = findPlainSignature(t, prev);
  if (found) {
    if (n) return t.slice(0, found.start) + `${SIG_LINE}\n${n}` + t.slice(found.end);
    // removed, with the blank line before it
    const before = t.slice(0, found.start).replace(/\n+$/, "");
    const after = t.slice(found.end).replace(/^\n+/, "");
    return before && after ? `${before}\n\n${after}` : before + after;
  }
  if (!insertIfMissing || !n) return t;
  const block = `${SIG_LINE}\n${n}`;
  const spot = signatureSpot(t);
  if (spot < 0) return `${t.replace(/\n+$/, "")}\n\n${block}`;
  const head = t.slice(0, spot).replace(/\n+$/, "");
  return `${head}\n\n${block}\n\n${t.slice(spot)}`;
}

/** What the person wrote themselves in plain text: without quoted lines, the signature or a forwarded message. */
export function writtenPlain(text: string): string {
  let t = lf(text);
  const fwd = [t.indexOf(FORWARDED), t.indexOf(tr(FORWARDED))].filter((i) => i >= 0);
  if (fwd.length) t = t.slice(0, Math.min(...fwd));
  const sig = findPlainSignature(t);
  if (sig) t = t.slice(0, sig.start);
  return t.split("\n").filter((l) => !l.startsWith(">")).join("\n");
}

/** Where what the person wrote ends in plain text (for writing help): before the signature, a quoted message (with its
 *  "On …, … wrote:" line) or a forwarded one. Line endings as given (a textarea's are \n). */
export function plainWrittenEnd(text: string): number {
  const ends = [text.length];
  const sig = findPlainSignature(text);
  if (sig) ends.push(sig.start);
  const fwd = [text.indexOf(FORWARDED), text.indexOf(tr(FORWARDED))].filter((i) => i >= 0);
  ends.push(...fwd);
  const quote = text.search(/^>/m);
  if (quote >= 0) {
    // the "On …, … wrote:" line, also with blank lines between it and the quote
    const before = text.slice(0, quote).replace(/\n+$/, "");
    const lineStart = before.lastIndexOf("\n") + 1;
    ends.push(before.slice(lineStart).trim().endsWith(":") ? lineStart : quote);
  }
  return Math.min(...ends);
}

/** Whether HTML from the editor has formatting that plain text cannot keep (so switching asks first). */
export const hasFormatting = (html: string) =>
  /<(b|strong|i|em|u|s|strike|del|a|img|ul|ol|h[1-6]|table|font|code|pre|hr)\b|\sstyle\s*=|data-signature="html"/i.test(html);

// ---- formatting choices in the rich editor: inline styles, so the message looks the same in other mail programs ----

/** Fonts most computers have, each with fallbacks; "" leaves the font to the reader's mail program. */
export const FONTS: { label: string; value: string }[] = [
  { label: N_("Default font"), value: "" },
  { label: N_("System"), value: "system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif" },
  { label: "Arial", value: "Arial, Helvetica, sans-serif" },
  { label: "Verdana", value: "Verdana, Geneva, sans-serif" },
  { label: "Trebuchet", value: "'Trebuchet MS', Helvetica, sans-serif" },
  { label: "Georgia", value: "Georgia, serif" },
  { label: "Times", value: "'Times New Roman', Times, serif" },
  { label: "Courier", value: "'Courier New', Courier, monospace" },
];

export const SIZES: { label: string; value: string }[] = [
  { label: N_("Small"), value: "12px" },
  { label: N_("Normal"), value: "" },
  { label: N_("Large"), value: "18px" },
  { label: N_("Larger"), value: "24px" },
  { label: N_("Huge"), value: "32px" },
];

/** Colours that read on a light page and a dark one; "Automatic" (none) is the reader's own text colour. */
export const COLORS: { label: string; value: string }[] = [
  { label: N_("Red"), value: "#c0392b" },
  { label: N_("Orange"), value: "#d35400" },
  { label: N_("Yellow"), value: "#b7950b" },
  { label: N_("Green"), value: "#1e8449" },
  { label: N_("Teal"), value: "#148f77" },
  { label: N_("Blue"), value: "#1f5fbf" },
  { label: N_("Purple"), value: "#7d3c98" },
  { label: N_("Grey"), value: "#707070" },
];

const fontId = (v: string) => v.toLowerCase().replace(/["']/g, "").replace(/\s*,\s*/g, ",").trim();
/** Which of FONTS a font-family is ("" for none, or one that is not in the list). */
export const fontKey = (css: string | null | undefined) => {
  if (!css) return "";
  const id = fontId(css);
  return FONTS.find((f) => f.value && fontId(f.value) === id)?.value ?? "";
};

/** A CSS colour as #rrggbb ("rgb(192, 57, 43)" as browsers give it back, "#abc"), or null. */
export function toHexColor(css: string | null | undefined): string | null {
  const v = (css ?? "").trim().toLowerCase();
  if (/^#[0-9a-f]{6}$/.test(v)) return v;
  if (/^#[0-9a-f]{3}$/.test(v)) return `#${[...v.slice(1)].map((c) => c + c).join("")}`;
  const m = v.match(/^rgba?\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})\s*(?:,\s*[\d.]+\s*)?\)$/);
  if (!m) return null;
  return `#${m.slice(1, 4).map((n) => Math.min(255, Number(n)).toString(16).padStart(2, "0")).join("")}`;
}

// ---- rich text to plain (in the page: needs the DOM) ----

const BLOCKS = new Set(["P", "DIV", "H1", "H2", "H3", "H4", "H5", "H6", "TABLE", "TR", "CENTER", "ADDRESS", "SECTION", "ARTICLE", "HEADER", "FOOTER", "DL", "DT", "DD", "FIGURE"]);

/** Lines without the spaces left over from the HTML's layout; at most one blank line in a row; no blank lines around it. */
function tidy(s: string): string {
  return s.split("\n").map((l) => (l === SIG_LINE ? l : l.replace(/^ +| +$/g, ""))).join("\n").replace(/\n{3,}/g, "\n\n").replace(/^\n+|\n+$/g, "");
}

function walk(n: Node, signature: string | undefined): string {
  if (n.nodeType === 3) return (n.textContent ?? "").replace(/[ \t\r\n]+/g, " ");
  if (n.nodeType !== 1) return "";
  const el = n as Element;
  const tag = el.tagName;
  const inner = () => Array.from(el.childNodes).map((c) => walk(c, signature)).join("");
  if (tag === "BR") return "\n";
  if (tag === "SCRIPT" || tag === "STYLE" || tag === "HEAD") return "";
  if (tag === "IMG") { const alt = el.getAttribute("alt")?.trim(); return alt ? `[${alt}]` : ""; }
  if (tag === "HR") return "\n\n----------\n\n";
  if (el.hasAttribute("data-signature")) {
    const s = (signature ?? tidy(inner())).trim();
    return s ? `\n\n${SIG_LINE}\n${s}\n\n` : "";
  }
  if (tag === "BLOCKQUOTE") { const t = tidy(inner()); return t ? `\n\n${quotePlain(t)}\n\n` : ""; }
  if (tag === "PRE") return `\n\n${el.textContent ?? ""}\n\n`;
  if (tag === "UL" || tag === "OL") return `\n\n${inner()}\n\n`;
  if (tag === "LI") {
    const list = el.parentElement;
    let mark = "- ";
    if (list?.tagName === "OL") {
      const start = Number(list.getAttribute("start")) || 1;
      mark = `${start + Array.from(list.children).filter((c) => c.tagName === "LI").indexOf(el)}. `;
    }
    return `\n${mark}${tidy(inner()).replace(/\n+/g, `\n${" ".repeat(mark.length)}`)}`;
  }
  if (tag === "A") {
    const text = inner();
    const href = el.getAttribute("href") ?? "";
    const shown = text.trim();
    return /^https?:/i.test(href) && shown && shown !== href && shown !== href.replace(/^https?:\/\//i, "").replace(/\/$/, "") ? `${text} <${href}>` : text;
  }
  if (tag === "TD" || tag === "TH") return `${inner()} `;
  if (BLOCKS.has(tag)) return `\n\n${inner()}\n\n`;
  return inner();
}

/**
 * The editor's HTML as plain text for writing on in plain-text mode: paragraphs apart by a blank line, quotes as "> "
 * lines, lists as "- " lines, links with their address. A signature block becomes "-- " and `signature` (the sender's
 * plain-text signature) when given, else the block's own text.
 */
export function htmlToPlainText(html: string, signature?: string): string {
  const doc = new DOMParser().parseFromString(`<body>${html}</body>`, "text/html");
  return tidy(walk(doc.body, signature));
}
