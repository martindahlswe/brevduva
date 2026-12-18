import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";

// A theme that pulls its message rows in from the list's edge must say by how much (--row-inset), so the selection
// checkbox moves in with the row instead of hanging over its rounded edge.
const dir = new URL("../ui/src/themes/", import.meta.url);

test("every theme that pads the message rows sets --row-inset to the same side padding", () => {
  let seen = 0;
  for (const f of readdirSync(dir).filter((n) => n.endsWith(".css"))) {
    const css = readFileSync(new URL(f, dir), "utf8");
    for (const [, body] of css.matchAll(/\.msg-row\s*\{([^}]*)\}/g)) {
      const pad = body!.match(/(?:^|;)\s*padding:\s*([^;]+);/);
      if (!pad) continue;
      const parts = pad[1]!.trim().split(/\s+/);
      const side = parts[1] ?? parts[0]!;
      if (side === "0") continue;
      seen++;
      assert.equal(body!.match(/--row-inset:\s*([^;]+);/)?.[1]?.trim(), side, `${f}: .msg-row has padding ${pad[1]} but no matching --row-inset`);
    }
  }
  assert.ok(seen >= 3, "the macOS, GNOME and KDE themes inset their rows");
});

test("the selection checkbox's position includes --row-inset", () => {
  const css = readFileSync(new URL("../ui/src/styles.css", import.meta.url), "utf8");
  const lefts = [...css.matchAll(/\.msg-check[^{]*\{[^}]*\bleft:\s*([^;]+);/g)].map((m) => m[1]!);
  assert.ok(lefts.length >= 3);
  for (const l of lefts) assert.match(l, /var\(--row-inset, 0px\)/);
});
