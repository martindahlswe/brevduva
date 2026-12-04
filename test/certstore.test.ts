import { test } from "node:test";
import assert from "node:assert/strict";
import { X509Certificate } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { certSource, readCertStore, syncCertStore } from "../src/certstore.ts";

/** The certificates this computer keeps, read the way this system keeps them (keychain, certificate store, NSS database). */

test("reads this computer's certificates as PEM, each one readable", async () => {
  const certs = await readCertStore();
  assert.ok(Array.isArray(certs));
  for (const c of certs) assert.doesNotThrow(() => new X509Certificate(c), c.slice(0, 80));
  assert.equal(new Set(certs).size, certs.length);
  assert.match(certSource, /keychain|certificate/);
});

test("writes the file for the service, and leaves it alone when nothing changed", async () => {
  const dir = mkdtempSync(join(tmpdir(), "brevduva-certs-"));
  try {
    const file = join(dir, "trusted-certs.pem");
    const n = await syncCertStore(file);
    assert.equal(typeof n, "number");
    const first = statSync(file);
    assert.equal(readFileSync(file, "utf8").match(/BEGIN CERTIFICATE/g)?.length ?? 0, n);
    if (process.platform !== "win32") assert.equal(first.mode & 0o777, 0o600);
    assert.equal(await syncCertStore(file), null);
    assert.equal(statSync(file).mtimeMs, first.mtimeMs);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});
