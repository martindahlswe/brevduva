// The load hook for brevduva-patches.mjs.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { STYLES } from "../../../scripts/styles.mjs";

const PATCHES = [...STYLES];
const marker = "/apps/api/src/";

export async function load(url, context, nextLoad) {
  const at = url.indexOf(marker);
  const file = at >= 0 ? url.slice(at + marker.length) : "";
  const mine = PATCHES.filter((p) => p.file === file);
  if (!mine.length) return nextLoad(url, context);
  let src = readFileSync(fileURLToPath(url), "utf8").replace(/\r\n/g, "\n");
  for (const p of mine) {
    if (!src.includes(p.from)) throw new Error(`${file} no longer contains ${p.from}: update scripts/styles.mjs`);
    src = src.replaceAll(p.from, p.to);
  }
  return nextLoad(url, { ...context, source: src });
}
