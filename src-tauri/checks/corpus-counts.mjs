// The rows of every table in a data folder's database, as JSON: node src-tauri/checks/corpus-counts.mjs <data folder>
// Starts the folder's own PostgreSQL on a socket of its own (the bundled binaries), counts, and shuts it down cleanly.
// For corpus-update.sh, which compares the counts of a folder before and after Brevduva 0.12 started on it.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const require = createRequire(join(root, "package.json"));
const pg = require("pg");
const pkg = readdirSync(join(root, "node_modules", "@embedded-postgres")).find((d) => d === `${process.platform}-${process.arch}`);
if (!pkg) throw new Error(`No PostgreSQL binaries for ${process.platform}-${process.arch}`);
const bin = join(root, "node_modules", "@embedded-postgres", pkg, "native", "bin");
const data = join(process.argv[2], "postgres");
const sock = mkdtempSync(join(tmpdir(), "bd-pg-"));
const ctl = (...a) => execFileSync(join(bin, "pg_ctl"), ["-D", data, ...a], { stdio: ["ignore", "ignore", "inherit"] });
ctl("-w", "-o", `-c listen_addresses= -k ${sock} -p 55431`, "start");
try {
  const c = new pg.Client({ host: sock, port: 55431, user: "ncmail", database: "ncmail" });
  await c.connect();
  const { rows } = await c.query("select tablename from pg_tables where schemaname = 'public' order by tablename");
  const counts = {};
  for (const { tablename } of rows) counts[tablename] = Number((await c.query(`select count(*) as n from "${tablename}"`)).rows[0].n);
  await c.end();
  console.log(JSON.stringify(counts));
} finally {
  ctl("-w", "-m", "fast", "stop");
  rmSync(sock, { recursive: true, force: true });
}
