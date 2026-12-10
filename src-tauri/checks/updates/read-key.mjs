// Reads <dir>/secret-key.enc as the Tauri app does and compares it with what write-key.cjs kept there.
//   node read-key.mjs <dir>
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { readSafeStorage } from "../../legacy/safestorage.mjs";
const dir = process.argv[2];
const expected = JSON.parse(readFileSync(join(dir, "expected.json"), "utf8"));
if (!expected.ok) { console.log(`Electron kept no secret-key.enc (backend ${expected.backend}): Brevduva then uses a plain secret-key file`); process.exit(0); }
const { text, how } = readSafeStorage(join(dir, "secret-key.enc"), { names: ["Brevduva"], profile: dir });
console.log(text === expected.key ? `ok: read the key Electron (${expected.backend}) kept, with ${how}` : `FAIL: read something else, with ${how}`);
process.exit(text === expected.key ? 0 : 1);
