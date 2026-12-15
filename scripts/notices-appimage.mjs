// The Ubuntu libraries in a built AppImage, held to its notices (scripts/notices.mjs), on the Ubuntu it was built on:
// each library file in it is traced to the Ubuntu package it came from (dpkg's file lists), and
//   - every package must have its Debian copyright file in the AppImage (usr/share/doc/<package>/copyright) or be on the
//     hand-kept list of those that don't (scripts/notices/appimage.json), whose copyright the notices carry instead;
//   - the copyright files may point only to the license texts the notices carry (a warning otherwise);
//   - the app's notices in the AppImage must be the AppImage's own (with the Ubuntu libraries), not the .deb's.
// Fails, naming what to add, when the list is short. With --packages, also writes the packages' exact names and versions
// (and their source packages'), for the written offer of their source: the release attaches it.
//   node scripts/notices-appimage.mjs <file.AppImage> [--packages <out.txt>]
import { execFileSync } from "node:child_process";
import { closeSync, existsSync, lstatSync, mkdtempSync, openSync, readdirSync, readFileSync, readSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const arg = (name) => { const i = process.argv.indexOf(name); return i > 0 ? process.argv[i + 1] : undefined; };
const image = process.argv[2] && !process.argv[2].startsWith("--") ? resolve(process.argv[2]) : null;
if (!image || !existsSync(image)) throw new Error("usage: node scripts/notices-appimage.mjs <file.AppImage> [--packages <out.txt>]");
const listOut = arg("--packages");
const handKept = JSON.parse(readFileSync(join(root, "scripts", "notices", "appimage.json"), "utf8")).withoutCopyright.map((p) => p.package);
// the texts in /usr/share/common-licenses the notices carry (scripts/notices.mjs); GPL and LGPL are links to the 3s
const carried = new Set(["GPL-2", "GPL-3", "LGPL-2", "LGPL-2.1", "LGPL-3", "Apache-2.0", "MPL-2.0", "GPL", "LGPL", "GPL-2.0", "GPL-3.0"]);

// unpacked (runners have no FUSE, and this needs none)
const work = mkdtempSync(join(tmpdir(), "appimage-"));
process.on("exit", () => rmSync(work, { recursive: true, force: true }));
execFileSync(image, ["--appimage-extract"], { cwd: work, stdio: ["ignore", "ignore", "inherit"] });
const app = join(work, "squashfs-root");
const all = [];
const walk = (dir) => {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    const st = lstatSync(p);
    if (st.isDirectory()) walk(p);
    else if (st.isFile()) all.push(p);
  }
};
for (const d of ["usr/lib", "usr/lib64", "lib", "lib64"]) if (existsSync(join(app, d))) walk(join(app, d));
// the libraries and programs (ELF), not the app's web files or the caches made at build time
const elf = (p) => { const b = Buffer.alloc(4); const fd = openSync(p, "r"); try { return readSync(fd, b, 0, 4, 0) === 4 && b.toString("latin1") === "\x7fELF"; } finally { closeSync(fd); } };
const files = all.filter(elf);

// file name -> the packages that install a file of that name under /lib or /usr/lib, and where (linuxdeploy puts most
// libraries straight in usr/lib, so the name is what is left to go by); and path -> package
const owners = new Map();
const byPath = new Map();
const info = "/var/lib/dpkg/info";
for (const f of readdirSync(info).filter((f) => f.endsWith(".list"))) {
  const pkg = f.slice(0, -".list".length).replace(/:.*$/, "");
  for (const line of readFileSync(join(info, f), "utf8").split("\n")) {
    if (!/^\/(usr\/)?lib(32|64|x32)?\//.test(line)) continue;
    const name = basename(line);
    (owners.get(name) ?? owners.set(name, []).get(name)).push({ pkg, path: line });
    byPath.set(line, pkg);
  }
}

const packages = new Map(); // package -> the AppImage's files from it
const unowned = [];
for (const f of files) {
  const rel = f.slice(app.length + 1);
  const candidates = owners.get(basename(f));
  if (!candidates) { unowned.push(rel); continue; }
  // a name more than one package has: the ones whose path ends most like this file's
  const parts = rel.split("/").reverse();
  const score = (path) => { const q = path.split("/").reverse(); let i = 0; while (i < parts.length && parts[i] === q[i]) i++; return i; };
  const best = Math.max(...candidates.map((c) => score(c.path)));
  // linuxdeploy copies what a name points to: libfoo.so (a -dev package's link) is the runtime package's libfoo.so.1.2
  const real = (c) => {
    let r;
    try { r = realpathSync(c.path); } catch { return c.pkg; }
    return byPath.get(r) ?? byPath.get(r.replace(/^\/usr\//, "/")) ?? byPath.get(`/usr${r}`) ?? c.pkg;
  };
  for (const p of new Set(candidates.filter((c) => score(c.path) === best).map(real))) (packages.get(p) ?? packages.set(p, []).get(p)).push(rel);
}
if (!packages.size) { console.error(`::error::no file in ${basename(image)} comes from an Ubuntu package: is this the system it was built on?`); process.exit(1); }

const problems = [];
const warnings = [];
const rows = [];
for (const pkg of [...packages.keys()].sort()) {
  const copyright = join(app, "usr", "share", "doc", pkg, "copyright");
  let how;
  if (existsSync(copyright)) {
    how = "copyright file";
    const points = [...readFileSync(copyright, "utf8").matchAll(/\/usr\/share\/common-licenses\/([A-Za-z0-9.+_-]+?)(?=[\s.,;:)'"]*(\s|$))/g)].map((m) => m[1]);
    const other = [...new Set(points)].filter((t) => !carried.has(t));
    if (other.length) warnings.push(`${pkg}: its copyright file points to /usr/share/common-licenses/${other.join(", ")}, which the AppImage's notices don't carry: add the text to scripts/notices.mjs if the package's code (not only its documentation) is under it`);
  } else if (handKept.includes(pkg)) how = "scripts/notices/appimage.json";
  else {
    how = "MISSING";
    problems.push(`${pkg} (${packages.get(pkg).slice(0, 3).join(", ")}${packages.get(pkg).length > 3 ? ", ..." : ""}) has no copyright file in the AppImage and is not in scripts/notices/appimage.json: add it there with its copyright and license (see /usr/share/doc/${pkg}/copyright on Ubuntu 22.04), and the license's text in scripts/notices/ if the notices don't carry it yet`);
  }
  rows.push(`${pkg.padEnd(40)} ${String(packages.get(pkg).length).padStart(3)} file(s)  ${how}`);
}
for (const pkg of handKept) if (!packages.has(pkg)) warnings.push(`${pkg} is in scripts/notices/appimage.json but the AppImage no longer carries it: it can go from the list`);

// the app's own notices in the AppImage: the AppImage's, with the Ubuntu libraries (stage.mjs puts it over the package's)
const notices = all.filter((f) => f.endsWith("/web/THIRD-PARTY-NOTICES.txt"));
if (notices.length !== 1) problems.push(`expected one web/THIRD-PARTY-NOTICES.txt in the AppImage, found ${notices.length}`);
else if (!readFileSync(notices[0], "utf8").includes("System libraries in the Linux AppImage")) problems.push(`${notices[0].slice(app.length + 1)} is the .deb's notices, not the AppImage's: stage.mjs's bundle.linux.appimage.files didn't take effect`);

console.log(`${basename(image)}: ${files.length} libraries and programs under usr/lib, from ${packages.size} Ubuntu packages\n${rows.join("\n")}`);
if (unowned.length) console.log(`\nNot from an Ubuntu package (the app's own, Tauri's, or made at build time): ${unowned.length}\n  ${unowned.join("\n  ")}`);
for (const w of warnings) console.log(`::warning::${w}`);

if (listOut) {
  // the exact versions, and the source packages and versions the written offer is for
  const fmt = "${Package}\t${Version}\t${Architecture}\t${source:Package}\t${source:Version}\n";
  const lines = execFileSync("dpkg-query", ["-W", "-f", fmt, ...packages.keys()], { encoding: "utf8" }).trim().split("\n").sort();
  const os = readFileSync("/etc/os-release", "utf8").match(/^PRETTY_NAME="?([^"\n]*)"?$/m)?.[1] ?? "unknown";
  writeFileSync(listOut, `# The Ubuntu packages whose libraries ${basename(image)} carries, built on ${os}.
# Their source: the source packages of these versions (https://launchpad.net/ubuntu/+source/<source package>), or ask
# at https://github.com/martindahlswe/brevduva/issues (THIRD-PARTY-NOTICES.txt in the AppImage).
# package\tversion\tarchitecture\tsource package\tsource version
${lines.join("\n")}
`);
  console.log(`\n${listOut}: ${lines.length} packages`);
}

if (problems.length) {
  console.error(`\n::error::The AppImage's notices don't cover all it carries (${problems.length}):\n  ${problems.join("\n  ")}`);
  process.exit(1);
}
console.log("\nEvery Ubuntu package in the AppImage has its copyright file in it or is in scripts/notices/appimage.json");
