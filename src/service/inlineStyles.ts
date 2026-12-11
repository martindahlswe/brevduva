/**
 * A message's own simple CSS rules, written into the style attributes of the elements they apply to, before the message's
 * HTML is cleaned for the reader (the cleaner drops <style> blocks and class attributes and keeps inline styles only).
 *
 * Outlook and Word put every line of a message in <p class="MsoNormal"> and take the paragraph margins away in a <style>
 * block (p.MsoNormal {margin:0cm}): without that rule each line of a signature stood a blank line apart from the next.
 *
 * Only `tag`, `.class` and `tag.class` selectors are used (most specific last, then in order of appearance), never for
 * <html> or <body>; at-rules (@media, @font-face, @page) and other selectors are left out. An element's own style comes
 * after, so it still wins. What comes out is cleaned as before: only the allowed properties and values are kept.
 * Brevduva applies this to NCMail's sanitizeEmailHtml while bundling (scripts/build.mjs).
 */

interface Rule { tag?: string; cls?: string; specificity: number; order: number; decls: [string, string][] }

const SIMPLE = /^([a-z][a-z0-9]*)?(?:\.([\w-]+))?$/i;

/** CSS without at-rules that have a block (nested blocks included). */
function withoutAtRules(css: string): string {
  let out = "";
  for (let i = 0; i < css.length; i++) {
    if (css[i] !== "@") { out += css[i]; continue; }
    const brace = css.indexOf("{", i), semi = css.indexOf(";", i);
    if (semi >= 0 && (brace < 0 || semi < brace)) { i = semi; continue; } // @import ...; @charset ...;
    if (brace < 0) break;
    let depth = 0, j = brace;
    for (; j < css.length; j++) {
      if (css[j] === "{") depth++;
      else if (css[j] === "}" && --depth === 0) break;
    }
    i = j;
  }
  return out;
}

function rulesOf(html: string): Rule[] {
  const rules: Rule[] = [];
  let order = 0;
  for (const [, block] of html.matchAll(/<style\b[^>]*>([\s\S]*?)<\/style\s*>/gi)) {
    const css = withoutAtRules(block!.replace(/<!--|-->/g, "").replace(/\/\*[\s\S]*?\*\//g, ""));
    for (const [, selectors, body] of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      const decls = body!.split(";").flatMap((d): [string, string][] => {
        const at = d.indexOf(":");
        if (at < 0) return [];
        const name = d.slice(0, at).trim().toLowerCase(), value = d.slice(at + 1).replace(/!\s*important/gi, "").trim();
        return name && value ? [[name, value]] : [];
      });
      if (!decls.length) continue;
      for (const s of selectors!.split(",")) {
        const m = SIMPLE.exec(s.trim());
        if (!m || (!m[1] && !m[2])) continue;
        const tag = m[1]?.toLowerCase();
        if (tag === "html" || tag === "body") continue;
        rules.push({ tag, cls: m[2]?.toLowerCase(), specificity: (m[2] ? 10 : 0) + (m[1] ? 1 : 0), order: order++, decls });
      }
    }
  }
  return rules.sort((a, b) => a.specificity - b.specificity || a.order - b.order);
}

const attrText = (s: string, quote: string) => s.replace(/&/g, "&amp;").replace(quote === '"' ? /"/g : /'/g, quote === '"' ? "&quot;" : "&#39;");

export function inlineStyles(html: string): string {
  if (!/<style\b/i.test(html)) return html;
  const rules = rulesOf(html);
  if (!rules.length) return html;
  return html.replace(/<([a-z][a-z0-9]*)\b((?:[^>"']|"[^"]*"|'[^']*')*)>/gi, (whole, name: string, attrs: string) => {
    const tag = name.toLowerCase();
    const c = /\sclass\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>"']+))/i.exec(attrs);
    const classes = (c ? (c[1] ?? c[2] ?? c[3] ?? "") : "").toLowerCase().split(/\s+/).filter(Boolean);
    const hit = rules.filter((r) => (!r.tag || r.tag === tag) && (!r.cls || classes.includes(r.cls)));
    if (!hit.length) return whole;
    const merged = new Map<string, string>();
    for (const r of hit) for (const [k, v] of r.decls) { merged.delete(k); merged.set(k, v); }
    const css = [...merged].map(([k, v]) => `${k}:${v}`).join(";");
    const st = /\sstyle\s*=\s*(?:"([^"]*)"|'([^']*)')/i.exec(attrs);
    if (st) {
      const quote = st[1] !== undefined ? '"' : "'";
      return `<${name}${attrs.replace(st[0], ` style=${quote}${attrText(css, quote)};${st[1] ?? st[2]}${quote}`)}>`;
    }
    const selfClosing = /\/\s*$/.test(attrs);
    const rest = selfClosing ? attrs.replace(/\/\s*$/, "") : attrs;
    return `<${name}${rest} style="${attrText(css, '"')}"${selfClosing ? " /" : ""}>`;
  });
}
