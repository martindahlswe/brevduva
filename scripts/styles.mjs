import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const inliner = join(dirname(fileURLToPath(import.meta.url)), "..", "src", "service", "inlineStyles.ts");

/**
 * The reader honours a message's own simple CSS rules (src/service/inlineStyles.ts): the service cleans a message's HTML
 * without its <style> blocks, so Outlook's p.MsoNormal {margin:0cm} was lost and every line of a signature stood a blank
 * line apart. The rules are written into the elements' style attributes before cleaning. The cleaner's version goes up,
 * so bodies cleaned before are cleaned again when opened. Changes to the service's source while bundling
 * (scripts/build.mjs), each of which must be found, so a change in it stops the build.
 */
export const STYLES = [
  { file: "content.ts", from: `import sanitizeHtml from "sanitize-html";`,
    to: `import sanitizeHtml from "sanitize-html";\nimport { inlineStyles as __inlineStyles } from ${JSON.stringify(inliner)};` },
  { file: "content.ts", from: "  const allowRemote = opts.allowRemote ?? true;\n",
    to: "  html = __inlineStyles(html);\n  const allowRemote = opts.allowRemote ?? true;\n" },
  { file: "content.ts", from: "export const SANITIZE_VERSION = 1;", to: "export const SANITIZE_VERSION = 2;" },
];
