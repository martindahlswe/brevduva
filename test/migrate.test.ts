import { test } from "node:test";
import assert from "node:assert/strict";
import { createCipheriv, pbkdf2Sync } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { decryptV10, legacyKeyDone, legacyKeyPending, moveLegacyData } from "../src/migrate.ts";

/** What Electron's safeStorage writes on macOS (checked against Electron itself when this was written). */
function encryptV10(text: string, password: string): Buffer {
  const cipher = createCipheriv("aes-128-cbc", pbkdf2Sync(password, "saltysalt", 1003, 16, "sha1"), Buffer.alloc(16, 0x20));
  return Buffer.concat([Buffer.from("v10"), cipher.update(text, "utf8"), cipher.final()]);
}

test("reads a key encrypted the way NCMail's keychain item did", () => {
  const key = Buffer.alloc(32, 7).toString("base64");
  assert.equal(decryptV10(encryptV10(key, "keychain password"), "keychain password"), key);
  assert.throws(() => decryptV10(encryptV10(key, "keychain password"), "another password"));
  assert.throws(() => decryptV10(Buffer.from("v11whatever"), "x"), /format/);
});

test("moves NCMail's data folder over once, and marks the key as still in the old keychain item", () => {
  const root = mkdtempSync(join(tmpdir(), "brevduva-migrate-"));
  const old = join(root, "NCMail Desktop"), now = join(root, "Brevduva");
  mkdirSync(join(old, "postgres"), { recursive: true });
  writeFileSync(join(old, "secret-key.enc"), "v10...");
  writeFileSync(join(old, "config.json"), "{}");
  assert.match(moveLegacyData(old, now) ?? "", /moved/);
  assert.ok(!existsSync(old));
  assert.equal(readFileSync(join(now, "config.json"), "utf8"), "{}");
  assert.ok(legacyKeyPending(now));
  legacyKeyDone(now);
  assert.ok(!legacyKeyPending(now));
  // nothing to do the second time, nor when there was never an old folder
  assert.equal(moveLegacyData(old, now), null);
  assert.equal(moveLegacyData(join(root, "nothing"), join(root, "fresh")), null);
});

test("leaves the old folder alone while NCMail still runs", { skip: process.platform === "win32" }, () => {
  const root = mkdtempSync(join(tmpdir(), "brevduva-migrate-"));
  const old = join(root, "NCMail Desktop");
  mkdirSync(old);
  symlinkSync(`somehost-${process.pid}`, join(old, "SingletonLock")); // this test's own process: certainly running
  assert.throws(() => moveLegacyData(old, join(root, "Brevduva")), /still running/);
  assert.ok(existsSync(old));
});

test("does not mistake a lock left behind by a crash for a running app", { skip: process.platform === "win32" }, () => {
  const root = mkdtempSync(join(tmpdir(), "brevduva-migrate-"));
  const old = join(root, "NCMail Desktop");
  mkdirSync(old);
  symlinkSync("somehost-999999", join(old, "SingletonLock"));
  assert.ok(moveLegacyData(old, join(root, "Brevduva")));
  assert.ok(!existsSync(join(root, "Brevduva", "SingletonLock")));
});
