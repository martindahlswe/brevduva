import { execFile } from "node:child_process";
import { existsSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

/**
 * People's certificates that this computer keeps: the keychains on a Mac (the login keychain, where Keychain Access and
 * Mail put them), the "Other People", "Personal" and "Trusted People" stores on Windows (where Outlook puts them), and the
 * shared NSS database on Linux (~/.pki/nssdb: Evolution, Chromium). They are written to one PEM file that the mail
 * service reads (NCMAIL_TRUSTED_CERTS): a signed message whose certificate is among them counts as trusted for the
 * addresses the certificate names. The service ignores CA certificates and ones without an address, so everything found is
 * written as it is. Only public certificates are read: nothing here asks for a password or touches private keys.
 */

const run = promisify(execFile);
const OPTS = { timeout: 30_000, maxBuffer: 64 * 1024 * 1024, windowsHide: true } as const;

/** What the service calls the place in its messages ("the certificate is the one your keychain holds for ..."). */
export const certSource = process.platform === "darwin" ? "your keychain"
  : process.platform === "win32" ? "the Windows certificate store"
  : "your certificate database";

const PEM = /-----BEGIN CERTIFICATE-----[\s\S]+?-----END CERTIFICATE-----/g;

async function mac(): Promise<string[]> {
  // the keychain search list (login and System); certificates are not secret, so no access prompt is shown
  const { stdout } = await run("/usr/bin/security", ["find-certificate", "-a", "-p"], OPTS);
  return stdout.match(PEM) ?? [];
}

async function windows(): Promise<string[]> {
  const script = "$ErrorActionPreference='SilentlyContinue';" +
    "foreach ($s in 'AddressBook','My','TrustedPeople') { Get-ChildItem -Path ('Cert:\\CurrentUser\\' + $s) | ForEach-Object {" +
    " '-----BEGIN CERTIFICATE-----'; [Convert]::ToBase64String($_.RawData, 'InsertLineBreaks'); '-----END CERTIFICATE-----' } }";
  const { stdout } = await run("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], OPTS);
  return stdout.replace(/\r\n/g, "\n").match(PEM) ?? [];
}

async function linux(): Promise<string[]> {
  const db = join(homedir(), ".pki", "nssdb");
  if (!existsSync(join(db, "cert9.db"))) return [];
  let list: string;
  try { list = (await run("certutil", ["-L", "-d", `sql:${db}`], OPTS)).stdout; }
  catch (e) { if ((e as { code?: string }).code === "ENOENT") return []; throw e; } // certutil (libnss3-tools) not installed
  const names = list.split("\n").map((l) => l.match(/^(.+?)\s+[a-zA-Z]*,[a-zA-Z]*,[a-zA-Z]*\s*$/)?.[1]?.trim()).filter((n): n is string => !!n);
  const out: string[] = [];
  for (const n of [...new Set(names)]) {
    try { out.push(...((await run("certutil", ["-L", "-d", `sql:${db}`, "-n", n, "-a"], OPTS)).stdout.match(PEM) ?? [])); } catch { /* gone meanwhile */ }
  }
  return out;
}

export async function readCertStore(): Promise<string[]> {
  const certs = process.platform === "darwin" ? await mac() : process.platform === "win32" ? await windows() : await linux();
  return [...new Set(certs.map((c) => c.trim()))];
}

/**
 * Writes the certificates to `file` when they changed (the service reads the file again when it changes). Returns how many
 * there are, or null when nothing was written.
 */
export async function syncCertStore(file: string): Promise<number | null> {
  const certs = await readCertStore();
  const text = certs.join("\n") + (certs.length ? "\n" : "");
  let old = "";
  try { old = readFileSync(file, "utf8"); } catch { /* first time */ }
  if (old === text && existsSync(file)) return null;
  writeFileSync(`${file}.tmp`, text, { mode: 0o600 });
  renameSync(`${file}.tmp`, file);
  return certs.length;
}
