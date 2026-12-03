// Moving over from the app's earlier name, NCMail: its data folder ("NCMail Desktop") and the key it kept in the
// system keychain under that name. Done once, on the first start of Brevduva, when Brevduva has no data of its own yet.
import { execFileSync } from "node:child_process";
import { createDecipheriv, pbkdf2Sync } from "node:crypto";
import { existsSync, readFileSync, readlinkSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const LEGACY_NAME = "NCMail";
/** In the data folder while the key is still encrypted with the old name's keychain item; holds that name. */
const MARK = "keychain-from";

/**
 * Moves the old data folder to the new place when the new one does not exist yet. Returns what it did, for the log.
 * Throws when the old app still runs (its database is open in that folder).
 */
export function moveLegacyData(oldDir: string, newDir: string): string | null {
  if (existsSync(newDir) || !existsSync(oldDir)) return null;
  if (running(oldDir)) throw new Error(`${LEGACY_NAME} is still running. Quit it, then start Brevduva again: your mail and settings are moved over once it has stopped.`);
  renameSync(oldDir, newDir);
  for (const f of ["SingletonLock", "SingletonSocket", "SingletonCookie"]) rmSync(join(newDir, f), { force: true });
  if (existsSync(join(newDir, "secret-key.enc"))) writeFileSync(join(newDir, MARK), LEGACY_NAME);
  return `moved the data folder over from ${oldDir}`;
}

/** Electron's single-instance lock is a symlink named after the host and process id of the app holding it (macOS, Linux). */
function running(dir: string): boolean {
  let pid: number;
  try { pid = Number(readlinkSync(join(dir, "SingletonLock")).split("-").pop()); } catch { return false; }
  if (!(pid > 0)) return false;
  try { process.kill(pid, 0); return true; } catch (e) { return (e as NodeJS.ErrnoException).code === "EPERM"; }
}

/** The key file is still encrypted with the old name's keychain item. */
export const legacyKeyPending = (dir: string) => existsSync(join(dir, MARK));
export const legacyKeyDone = (dir: string) => rmSync(join(dir, MARK), { force: true });

/**
 * Reads the key file made under the old name. On macOS the keychain item "NCMail Safe Storage" holds the password it is
 * encrypted with; macOS asks once whether Brevduva may read it. (On Windows the key moves with the data folder and needs
 * nothing; on Linux the old name was never released.)
 */
export function readLegacyKey(dir: string): string {
  if (process.platform !== "darwin") throw new Error("The key made by NCMail can only be moved over on macOS.");
  const password = execFileSync("/usr/bin/security", ["find-generic-password", "-w", "-s", `${LEGACY_NAME} Safe Storage`, "-a", `${LEGACY_NAME} Key`], { encoding: "utf8", timeout: 120_000 }).trim();
  return decryptV10(readFileSync(join(dir, "secret-key.enc")), password);
}

/** Chromium's macOS format for safeStorage: "v10", then AES-128-CBC with a key derived from the keychain password. */
export function decryptV10(blob: Buffer, password: string): string {
  if (blob.subarray(0, 3).toString("latin1") !== "v10") throw new Error("The key file is not in the format NCMail wrote.");
  const key = pbkdf2Sync(password, "saltysalt", 1003, 16, "sha1");
  const decipher = createDecipheriv("aes-128-cbc", key, Buffer.alloc(16, 0x20));
  return Buffer.concat([decipher.update(blob.subarray(3)), decipher.final()]).toString("utf8");
}
