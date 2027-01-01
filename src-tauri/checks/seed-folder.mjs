// A 1.x data folder for the checks, without a mail server: what 0.12's legacy/seed.mjs made on PostgreSQL until 1.3.
// The app makes the database and fills the Inbox (a bench build, BREVDUVA_BENCH_SEED: core/src/seed.rs); this adds what
// it can't make by itself, in two steps around the app's first start:
//   node seed-folder.mjs key <folder>       a new data key in <folder>/secret-key (the plain file the app reads when
//                                           BREVDUVA_SPIKE_DATA is set and no keychain is used)
//   ... start the app once on <folder>, so it makes brevduva.sqlite, and quit it ...
//   node seed-folder.mjs account <folder>   an account with its identity and folders (Inbox, Sent, Drafts, Archive,
//                                           Trash, Junk), its servers on a closed port (127.0.0.1:9), so syncing fails
//                                           quietly and never touches the seeded mail
//   ... start it again with BREVDUVA_BENCH_SEED=<n>: it fills the Inbox with n messages and the newsletter ...
// linux/inside.sh seed does all of it.
import { createCipheriv, randomBytes, randomUUID } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";

const [step, folder] = process.argv.slice(2);
if (!["key", "account"].includes(step) || !folder) throw new Error("usage: node seed-folder.mjs key|account <folder>");
const keyFile = join(folder, "secret-key");

if (step === "key") {
  mkdirSync(folder, { recursive: true });
  if (existsSync(join(folder, "brevduva.sqlite"))) throw new Error(`${folder} has a database already`);
  writeFileSync(keyFile, `${randomBytes(32).toString("base64")}\n`, { mode: 0o600 });
  console.log(`seed: a new key in ${keyFile}`);
} else {
  const key = Buffer.from(readFileSync(keyFile, "utf8").trim(), "base64");
  if (key.length !== 32) throw new Error(`${keyFile} doesn't hold a 32-byte key`);
  /** A secret as the store keeps it (brevduva-store secrets.rs `seal`): "v1:" + base64(iv | tag | ciphertext), AES-256-GCM. */
  const seal = (plain) => {
    const iv = randomBytes(12);
    const c = createCipheriv("aes-256-gcm", key, iv);
    const data = Buffer.concat([c.update(plain, "utf8"), c.final()]);
    return `v1:${Buffer.concat([iv, c.getAuthTag(), data]).toString("base64")}`;
  };
  const id = () => randomUUID().replaceAll("-", "");
  const db = new DatabaseSync(join(folder, "brevduva.sqlite"));
  const have = db.prepare("select count(*) as n from accounts").get().n;
  if (have > 0) throw new Error(`${folder} has an account already`);
  const now = Date.now();
  const account = id();
  db.exec("begin");
  db.prepare(`insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc,
      smtp_host, smtp_port, smtp_security, smtp_username, smtp_password_enc, created_at)
    values (?, ?, ?, '127.0.0.1', 9, 'none', ?, ?, '127.0.0.1', 9, 'none', ?, ?, ?)`)
    .run(account, "Bench", "bench@example.org", "bench", seal("bench"), "bench", seal("bench"), now);
  db.prepare("insert into identities (id, account_id, name, email, is_default, created_at) values (?, ?, ?, ?, 1, ?)")
    .run(id(), account, "Bench", "bench@example.org", now);
  // (INBOX marked as a sync marks it: the app opens the folder that is, else the first, which is the empty Drafts)
  const folders = [["INBOX", "Inbox", "\\Inbox"], ["Sent", "Sent", "\\Sent"], ["Drafts", "Drafts", "\\Drafts"],
    ["Archive", "Archive", "\\Archive"], ["Trash", "Trash", "\\Trash"], ["Junk", "Junk", "\\Junk"]];
  const add = db.prepare("insert into folders (account_id, path, name, delimiter, special_use) values (?, ?, ?, '/', ?)");
  for (const [path, name, special] of folders) add.run(account, path, name, special);
  db.exec("commit");
  db.close();
  console.log(`seed: an account (bench@example.org on 127.0.0.1:9) with ${folders.length} folders in ${folder}`);
}
