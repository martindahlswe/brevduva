// The Tauri app reads the key the Electron app kept (src-tauri/legacy/safestorage.mjs). Blobs made here the way Chromium
// makes them; test/fixtures/safestorage/ holds ones the real Electron 45 wrote, where a system to make them was at hand.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createCipheriv, pbkdf2Sync, randomBytes } from "node:crypto";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
// @ts-expect-error: plain JavaScript
import { readSafeStorage } from "../src-tauri/legacy/safestorage.mjs";

const KEY = randomBytes(32).toString("base64");
const dir = mkdtempSync(join(tmpdir(), "safestorage-"));
const cbc = (prefix: string, password: string, iterations: number) => {
  const c = createCipheriv("aes-128-cbc", pbkdf2Sync(password, "saltysalt", iterations, 16, "sha1"), Buffer.alloc(16, 0x20));
  return Buffer.concat([Buffer.from(prefix), c.update(KEY, "utf8"), c.final()]);
};
const file = (name: string, blob: Buffer) => { const f = join(dir, name); writeFileSync(f, blob); return f; };
const none = { keychainPassword: () => null, keyringPasswords: () => [], dpapiUnprotect: () => { throw new Error("no"); } };

test("macOS: the keychain item's password, trying the app's names in turn", () => {
  const f = file("mac.enc", cbc("v10", "hunter2", 1003));
  const sys = { ...none, keychainPassword: (n: string) => (n === "Brevduva" ? "hunter2" : null) };
  const r = readSafeStorage(f, { names: ["Electron", "Brevduva"], platform: "darwin", sys });
  assert.equal(r.text, KEY);
  assert.match(r.how, /Brevduva Safe Storage/);
  assert.throws(() => readSafeStorage(f, { names: ["Brevduva"], platform: "darwin", sys: none }), /no keychain item/);
});

test("Linux: v11 with the keyring's password, v10 with Chromium's fixed one", () => {
  const v11 = file("linux11.enc", cbc("v11", "s3cret", 1));
  const sys = { ...none, keyringPasswords: (n: string) => (n === "Brevduva" ? [["the Secret Service", "wrong"], ["KWallet", "s3cret"]] : []) };
  assert.equal(readSafeStorage(v11, { names: ["Brevduva"], platform: "linux", sys }).text, KEY);
  assert.throws(() => readSafeStorage(v11, { names: ["Brevduva"], platform: "linux", sys: none }), /no password for it found/);
  const v10 = file("linux10.enc", cbc("v10", "peanuts", 1));
  assert.equal(readSafeStorage(v10, { names: ["Brevduva"], platform: "linux", sys: none }).text, KEY);
});

test("Windows: AES-256-GCM with the key from Local State", () => {
  const key = randomBytes(32), nonce = randomBytes(12);
  const c = createCipheriv("aes-256-gcm", key, nonce);
  const body = Buffer.concat([c.update(KEY, "utf8"), c.final()]);
  const f = file("win.enc", Buffer.concat([Buffer.from("v10"), nonce, body, c.getAuthTag()]));
  const wrapped = Buffer.from("not really dpapi");
  writeFileSync(join(dir, "Local State"), JSON.stringify({ os_crypt: { encrypted_key: Buffer.concat([Buffer.from("DPAPI"), wrapped]).toString("base64") } }));
  const sys = { ...none, dpapiUnprotect: (b: Buffer) => { assert.deepEqual(b, wrapped); return key; } };
  assert.equal(readSafeStorage(f, { names: ["Brevduva"], platform: "win32", profile: dir, sys }).text, KEY);
});
