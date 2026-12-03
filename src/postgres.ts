import { spawn, execFileSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync, chmodSync } from "node:fs";
import { join } from "node:path";
import pg from "pg";

/**
 * A private PostgreSQL server for the desktop app, run from the binaries shipped with it (the embedded-postgres packages).
 *
 * On macOS and Linux it listens on no network port at all, only on a Unix socket in a folder only this user can open, so
 * nothing else can reach it. Windows has no such socket for the client library, so there it listens on the loopback
 * address with a random password kept next to the data. On Windows the server is started through pg_ctl, which drops
 * administrator rights first: PostgreSQL refuses to run with them, and an app run as administrator (or by an
 * administrator with UAC off) would otherwise not start.
 */
export interface PostgresOptions {
  binDir: string;
  dataDir: string;
  socketDir: string;
  log: (line: string) => void;
}

const USER = "ncmail";
const WINDOWS = process.platform === "win32";
const exe = (name: string) => (WINDOWS ? `${name}.exe` : name);

export class Postgres {
  private proc: ChildProcess | null = null;
  private port = 5432;
  private password = "";
  private exited: Promise<void> = Promise.resolve();
  private windowsUp = false;

  constructor(private o: PostgresOptions) {}

  /** A connection string for one database of this server. */
  url(db: string): string {
    if (WINDOWS) return `postgres://${USER}:${encodeURIComponent(this.password)}@127.0.0.1:${this.port}/${db}`;
    return `postgres://${USER}@/${db}?host=${encodeURIComponent(this.o.socketDir)}`;
  }

  private bin(name: string) { return join(this.o.binDir, exe(name)); }

  /** Creates the data folder the first time. */
  async init(): Promise<void> {
    mkdirSync(this.o.socketDir, { recursive: true, mode: 0o700 });
    if (!WINDOWS) chmodSync(this.o.socketDir, 0o700);
    const pwFile = join(this.o.dataDir, "..", "postgres-password");
    if (WINDOWS) {
      if (!existsSync(pwFile)) writeFileSync(pwFile, (await import("node:crypto")).randomBytes(24).toString("base64url"), { mode: 0o600 });
      this.password = readFileSync(pwFile, "utf8").trim();
    }
    if (existsSync(join(this.o.dataDir, "PG_VERSION"))) return;
    // A half-made data folder from an earlier attempt that failed is started over.
    rmSync(this.o.dataDir, { recursive: true, force: true });
    this.o.log("creating the database folder");
    const args = ["-D", this.o.dataDir, "-U", USER, "-E", "UTF8", "--locale=C", "--no-instructions"];
    if (WINDOWS) {
      args.push("--auth=scram-sha-256", `--pwfile=${pwFile}`);
    } else {
      args.push("--auth-local=trust", "--auth-host=reject");
    }
    await run(this.bin("initdb"), args, this.o.log);
  }

  /** Starts the server and waits until it takes connections. */
  async start(): Promise<void> {
    if (WINDOWS) return this.startWindows();
    await this.clearStaleLock();
    if (WINDOWS) this.port = await freePort();
    const args = ["-D", this.o.dataDir, "-p", String(this.port),
      "-c", `listen_addresses=${WINDOWS ? "127.0.0.1" : ""}`,
      "-c", `unix_socket_directories=${WINDOWS ? "" : this.o.socketDir}`,
      "-c", "max_connections=50",
      "-c", "logging_collector=off"];
    this.o.log(`starting PostgreSQL from ${this.o.binDir}`);
    const proc = spawn(this.bin("postgres"), args, { stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
    this.proc = proc;
    let tail = "";
    const out = (b: Buffer) => { const s = b.toString(); tail = (tail + s).slice(-4000); for (const l of s.split("\n")) if (l.trim()) this.o.log(l); };
    proc.stdout!.on("data", out);
    proc.stderr!.on("data", out);
    let exitedEarly: Error | null = null;
    this.exited = new Promise((resolve) => proc.once("exit", (code, sig) => {
      exitedEarly = new Error(`PostgreSQL stopped (${sig ?? `exit code ${code}`}).\n${tail}`);
      this.proc = null;
      resolve();
    }));
    const deadline = Date.now() + 60_000;
    for (;;) {
      if (exitedEarly) throw exitedEarly;
      try {
        const c = new pg.Client({ connectionString: this.url("postgres") });
        await c.connect();
        await c.end();
        return;
      } catch (e: any) {
        if (Date.now() > deadline) throw new Error(`PostgreSQL did not start in time: ${e?.message}\n${tail}`);
        await sleep(150);
      }
    }
  }

  /** Creates the database if it is not there yet. */
  async ensureDatabase(name: string): Promise<void> {
    const c = new pg.Client({ connectionString: this.url("postgres") });
    await c.connect();
    try {
      const { rowCount } = await c.query("select 1 from pg_database where datname = $1", [name]);
      if (!rowCount) await c.query(`create database "${name.replace(/"/g, "")}"`);
    } finally {
      await c.end();
    }
  }

  get running() { return this.proc !== null || this.windowsUp; }

  private get serverLog() { return join(this.o.dataDir, "..", "logs", "postgres-server.log"); }

  /** Windows: pg_ctl starts the server with administrator rights removed, and waits until it takes connections. */
  private async startWindows(): Promise<void> {
    const pgCtl = this.bin("pg_ctl");
    if (existsSync(join(this.o.dataDir, "postmaster.pid"))) {
      // a server of ours left running when the app crashed is stopped; a lock left by one that is gone is cleared by the next start
      try { await run(pgCtl, ["stop", "-D", this.o.dataDir, "-m", "fast", "-w", "-t", "30"], this.o.log); this.o.log("stopped a PostgreSQL left running from before"); }
      catch { /* none running */ }
    }
    this.port = await freePort();
    this.o.log(`starting PostgreSQL from ${this.o.binDir}`);
    const opts = `-p ${this.port} -c listen_addresses=127.0.0.1 -c max_connections=50 -c logging_collector=off`;
    try {
      await run(pgCtl, ["start", "-D", this.o.dataDir, "-w", "-t", "60", "-l", this.serverLog, "-o", opts], this.o.log);
    } catch (e) {
      let tail = "";
      try { tail = readFileSync(this.serverLog, "utf8").slice(-2000); } catch { /* no log */ }
      throw new Error(`${(e as Error).message}\n${tail}`);
    }
    this.windowsUp = true;
  }

  /** A fast shutdown (open transactions are rolled back, data is safe); forced after a while. */
  async stop(): Promise<void> {
    if (WINDOWS) {
      if (!this.windowsUp) return;
      await run(this.bin("pg_ctl"), ["stop", "-D", this.o.dataDir, "-m", "fast", "-w", "-t", "30"], this.o.log)
        .catch(() => run(this.bin("pg_ctl"), ["stop", "-D", this.o.dataDir, "-m", "immediate", "-w"], this.o.log));
      this.windowsUp = false;
      return;
    }
    const p = this.proc;
    if (!p) return;
    p.kill(WINDOWS ? undefined : "SIGINT");
    const t = setTimeout(() => p.kill("SIGKILL"), 15_000);
    await this.exited;
    clearTimeout(t);
  }

  /**
   * After a crash the server may have been left behind, or its lock file left over. A server of ours still running is
   * stopped (checked by its command name, so an unrelated program that got the same process id is left alone).
   */
  private async clearStaleLock() {
    const lock = join(this.o.dataDir, "postmaster.pid");
    if (!existsSync(lock)) return;
    const pid = Number(readFileSync(lock, "utf8").split("\n")[0]);
    if (pid > 0 && alive(pid) && isPostgres(pid)) {
      this.o.log(`stopping a PostgreSQL left running from before (pid ${pid})`);
      try { process.kill(pid, "SIGINT"); } catch { /* gone */ }
      const until = Date.now() + 15_000;
      while (alive(pid) && Date.now() < until) await sleep(100);
      if (alive(pid)) try { process.kill(pid, "SIGKILL"); } catch { /* gone */ }
    }
    if (existsSync(lock) && !(pid > 0 && alive(pid))) rmSync(lock, { force: true });
  }
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
function alive(pid: number) { try { process.kill(pid, 0); return true; } catch (e: any) { return e?.code === "EPERM"; } }
function isPostgres(pid: number) {
  if (WINDOWS) return true;
  try { return /postgres/i.test(execFileSync("ps", ["-p", String(pid), "-o", "comm="], { encoding: "utf8" })); } catch { return false; }
}

function run(cmd: string, args: string[], log: (s: string) => void): Promise<void> {
  return new Promise((resolve, reject) => {
    const p = spawn(cmd, args, { stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
    let tail = "";
    const out = (b: Buffer) => { const s = b.toString(); tail = (tail + s).slice(-4000); for (const l of s.split("\n")) if (l.trim()) log(l); };
    p.stdout!.on("data", out);
    p.stderr!.on("data", out);
    p.on("error", reject);
    p.on("exit", (code) => (code === 0 ? resolve() : reject(new Error(`${cmd} failed (exit code ${code}).\n${tail}`))));
  });
}

export async function freePort(preferred?: number): Promise<number> {
  const net = await import("node:net");
  const tryPort = (port: number) => new Promise<number | null>((resolve) => {
    const s = net.createServer();
    s.once("error", () => resolve(null));
    s.listen(port, "127.0.0.1", () => { const p = (s.address() as any).port; s.close(() => resolve(p)); });
  });
  if (preferred && (await tryPort(preferred))) return preferred;
  return (await tryPort(0))!;
}
