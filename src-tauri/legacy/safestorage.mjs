// Reads what Electron's safeStorage wrote (Chromium's os_crypt), so the Tauri app can open a data folder the Electron
// app made (docs/rust-tauri-plan.md, "Moving people over from Electron", 3). Read only: nothing is written back.
//   macOS    "v10" + AES-128-CBC; key = PBKDF2-SHA1(keychain password, "saltysalt", 1003, 16); the password is the
//            keychain item "<name> Safe Storage" (account "<name> Key")
//   Windows  "v10" + 12-byte nonce + AES-256-GCM (16-byte tag at the end); the key is in the profile's "Local State"
//            (os_crypt.encrypted_key: "DPAPI" + a blob only this Windows user can unprotect)
//   Linux    "v11" + AES-128-CBC; key = PBKDF2-SHA1(password, "saltysalt", 1, 16), the password from the system keyring
//            (Secret Service or KWallet); or "v10" the same with the fixed password "peanuts" (no keyring)
// The IV for AES-CBC is 16 spaces. Each reader takes what it needs from the system through `sys`, so tests can give
// it blobs and passwords without a keychain.
import { execFileSync } from "node:child_process";
import { createDecipheriv, pbkdf2Sync } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const IV = Buffer.alloc(16, 0x20);

/** AES-128-CBC as Chromium does it on macOS and Linux. */
export function decryptCbc(blob, password, iterations) {
  const d = createDecipheriv("aes-128-cbc", pbkdf2Sync(password, "saltysalt", iterations, 16, "sha1"), IV);
  // a wrong password still passes the padding check about once in 256 tries: what comes out must be text too, as in
  // the Rust reader (migrate/src/safestorage.rs), so the next password is tried
  return new TextDecoder("utf-8", { fatal: true }).decode(Buffer.concat([d.update(blob.subarray(3)), d.final()]));
}

/** AES-256-GCM as Chromium does it on Windows, with the key from Local State. */
export function decryptGcm(blob, key) {
  const nonce = blob.subarray(3, 15), tag = blob.subarray(blob.length - 16), body = blob.subarray(15, blob.length - 16);
  const d = createDecipheriv("aes-256-gcm", key, nonce);
  d.setAuthTag(tag);
  return Buffer.concat([d.update(body), d.final()]).toString("utf8");
}

const prefix = (blob) => blob.subarray(0, 3).toString("latin1");

/**
 * The text in `file` (secret-key.enc), for an Electron app called one of `names` (tried in turn; the data folder's name
 * says which first). Returns { text, how } or throws with what was tried.
 */
export function readSafeStorage(file, { names, platform = process.platform, profile, sys = systemAccess } = {}) {
  const blob = readFileSync(file);
  const kind = prefix(blob);
  const tried = [];
  if (platform === "win32") {
    if (kind !== "v10") throw new Error(`${file} is not in the format Electron writes on Windows (${JSON.stringify(kind)})`);
    const state = JSON.parse(readFileSync(join(profile, "Local State"), "utf8"));
    const wrapped = Buffer.from(state?.os_crypt?.encrypted_key ?? "", "base64");
    if (wrapped.subarray(0, 5).toString("latin1") !== "DPAPI") throw new Error(`the key in ${join(profile, "Local State")} is not one Electron wrote`);
    const key = sys.dpapiUnprotect(wrapped.subarray(5));
    return { text: decryptGcm(blob, key), how: "the Windows user's key (DPAPI)" };
  }
  if (platform === "darwin") {
    if (kind !== "v10") throw new Error(`${file} is not in the format Electron writes on macOS (${JSON.stringify(kind)})`);
    for (const name of names) {
      const password = sys.keychainPassword(name);
      if (password == null) { tried.push(`no keychain item "${name} Safe Storage"`); continue; }
      try { return { text: decryptCbc(blob, password, 1003), how: `the keychain item "${name} Safe Storage"` }; }
      catch (e) { tried.push(`"${name} Safe Storage": ${e.message}`); }
    }
    throw new Error(`could not read ${file} with the keychain (${tried.join("; ")})`);
  }
  // Linux
  if (kind === "v10") return { text: decryptCbc(blob, "peanuts", 1), how: "Chromium's fixed key (no keyring was used)" };
  if (kind !== "v11") throw new Error(`${file} is not in the format Electron writes on Linux (${JSON.stringify(kind)})`);
  for (const name of names) {
    for (const [where, password] of sys.keyringPasswords(name)) {
      try { return { text: decryptCbc(blob, password, 1), how: `the password in ${where}` }; }
      catch (e) { tried.push(`${where}: ${e.message}`); }
    }
  }
  throw new Error(`could not read ${file} with the system keyring (${tried.length ? tried.join("; ") : "no password for it found in the Secret Service or KWallet"})`);
}

const run = (cmd, args, opts = {}) => {
  try { return execFileSync(cmd, args, { encoding: "utf8", timeout: 120_000, stdio: ["ignore", "pipe", "ignore"], ...opts }); }
  catch { return null; }
};

/** The system's side, for readSafeStorage. */
export const systemAccess = {
  /** macOS: the keychain item's password, or null (macOS asks once whether this may read the Electron app's item). */
  keychainPassword(name) {
    const out = run("/usr/bin/security", ["find-generic-password", "-w", "-s", `${name} Safe Storage`, "-a", `${name} Key`]);
    return out == null ? null : out.trim();
  },
  /** Windows: DPAPI-unprotects a blob for the current user, through PowerShell (Node has no DPAPI of its own). */
  dpapiUnprotect(blob) {
    const script = "Add-Type -AssemblyName System.Security; [Convert]::ToBase64String([Security.Cryptography.ProtectedData]::Unprotect([Convert]::FromBase64String($env:BD_BLOB), $null, 'CurrentUser'))";
    const out = run("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], { env: { ...process.env, BD_BLOB: blob.toString("base64") }, windowsHide: true });
    if (out == null) throw new Error("Windows could not unprotect the key in Local State (DPAPI): is this the Windows user that used the Electron app?");
    return Buffer.from(out.trim(), "base64");
  },
  /**
   * Linux: the passwords the keyring holds for the app, as [where, password]: the Secret Service (libsecret's
   * secret-tool, with the attributes Chromium uses; Electron names the application after the app) and KWallet.
   */
  keyringPasswords(name) {
    const found = [];
    for (const app of [name, name.toLowerCase()]) {
      for (const schema of ["chrome_libsecret_os_crypt_password_v2", "chrome_libsecret_os_crypt_password_v1"]) {
        const out = run("secret-tool", ["lookup", "xdg:schema", schema, "application", app]);
        if (out) found.push([`the Secret Service (${schema}, application ${app})`, out.replace(/\n$/, "")]);
      }
    }
    for (const tool of ["kwallet-query", "kwallet-query6", "kwallet-query5"]) {
      const out = run(tool, ["-r", `${name} Safe Storage`, "-f", `${name} Keys`, "kdewallet"]);
      if (out && !/not found|failed/i.test(out)) { found.push([`KWallet ("${name} Safe Storage")`, out.replace(/\n$/, "")]); break; }
    }
    return found;
  },
};
