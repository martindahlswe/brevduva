// Builds the desktop app into dist/: the Electron main and preload scripts, and the NCMail service bundled into one file.
// With --stage it also lays out stage/ for electron-builder: a package.json without dependencies (everything is bundled),
// the build output, the web app and the PostgreSQL binaries for this platform.
import { build } from "esbuild";
import { cpSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { INVITES } from "./invites.mjs";
import { STYLES } from "./styles.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..");
const api = join(root, "ncmail", "apps", "api");
const web = join(root, "ui", "dist");
const dist = join(root, "dist");
const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
rmSync(dist, { recursive: true, force: true });

/**
 * Where the NCMail service names itself to others, Brevduva names itself instead: the IMAP ID command (RFC 2971, what mail
 * server logs show as the client), the User-Agent of calendar and contacts requests and of one-click unsubscribe requests,
 * the Nextcloud login flow (Nextcloud names the app password it creates after it: Settings > Security lists "Brevduva"),
 * the PRODID of events it writes (and of invitations it converts from vCalendar 1.0 and winmail.dat), and the
 * Reporting-UA of read receipts.
 * Files are named by their path in apps/api/src. Each must be found, so a change in NCMail stops the build rather than
 * letting the app quietly call itself NCMail again.
 */
const UA = JSON.stringify(`Brevduva/${pkg.version}`);
const IDENTITY = [
  ...INVITES,
  ...STYLES,
  { file: "mail.ts", from: `clientInfo: { name: "NCMail",`, to: `clientInfo: { name: "Brevduva",` },
  // the app's token comes in Brevduva's header (proxy.rs, the launcher), as the Rust service (adapters/http) takes it
  { file: "desktop.ts", from: `req.headers["x-ncmail-desktop"]`, to: `req.headers["x-brevduva-desktop"]` },
  { file: "mail.ts", from: `"support-url": "https://github.com/martindahlswe/ncmail/issues"`, to: `"support-url": ${JSON.stringify(`${pkg.homepage.replace(/#.*$/, "")}/issues`)}` },
  { file: "dav/client.ts", from: `"user-agent": "NCMail"`, to: `"user-agent": ${UA}` },
  { file: "unsubscribe.ts", from: `"user-agent": "NCMail"`, to: `"user-agent": ${UA}` },
  { file: "nextcloud/link.ts", from: `"user-agent": "Mail"`, to: `"user-agent": "Brevduva"` },
  { file: "dav/events.ts", from: `"-//NCMail//NCMail//EN"`, to: `"-//Brevduva//Brevduva//EN"` },
  { file: "nextcloud/integrations.ts", from: `"PRODID:-//NCMail//EN"`, to: `"PRODID:-//Brevduva//EN"` },
  { file: "mdn.ts", from: `o.product ?? "NCMail"`, to: `o.product ?? "Brevduva"` },
  { file: "calendar/vcal.ts", from: `"PRODID:-//NCMail//vCalendar 1.0//EN"`, to: `"PRODID:-//Brevduva//vCalendar 1.0//EN"` },
  { file: "calendar/tnef.ts", from: `"PRODID:-//NCMail//TNEF//EN"`, to: `"PRODID:-//Brevduva//TNEF//EN"` },
  { file: "dav/vcard.ts", from: `"PRODID:-//NCMail//NCMail//EN"`, to: `"PRODID:-//Brevduva//Brevduva//EN"` },

];

// The app's icon for the page's header (after the traffic lights), as a data: URL the page can show as it is
const icon = `data:image/svg+xml;base64,${readFileSync(join(root, "build", "icon.svg")).toString("base64")}`;
const electronCommon = { bundle: true, platform: "node", target: "node22", format: "cjs", external: ["electron"], sourcemap: "linked", logLevel: "warning" };
// This version's section of CHANGELOG.md: the app shows a few lines of it once, on the first start after updating to it
const changelog = readFileSync(join(root, "CHANGELOG.md"), "utf8").split("\n");
const at = changelog.findIndex((l) => l.startsWith(`## [${pkg.version}]`));
const changes = at < 0 ? "" : changelog.slice(at, changelog.findIndex((l, i) => i > at && l.startsWith("## ")) >>> 0).join("\n");
await build({ ...electronCommon, entryPoints: [join(root, "src", "main.ts")], outfile: join(dist, "main.cjs"), external: ["electron", "pg-native"], define: { BREVDUVA_CHANGES: JSON.stringify(changes), BREVDUVA_ICON: JSON.stringify(icon) } });
// the menu bar and tray icons (made by scripts/tray-icons.cjs), next to main.cjs, which loads them from there
cpSync(join(root, "build", "tray"), join(dist, "tray"), { recursive: true });
await build({ ...electronCommon, entryPoints: [join(root, "src", "preload.ts")], outfile: join(dist, "preload.cjs"), sourcemap: false });

// The service: ESM (it awaits at the top level). Bundled CommonJS dependencies still expect require/__dirname, given here.
// Two changes to its source while bundling (esbuild uses the first onLoad that answers, so both are in one plugin):
// - It loads nodemailer's address parser through createRequire(import.meta.url), which a bundler cannot follow: make it an import.
// - Where it names itself to mail servers and web sites, it says Brevduva instead of NCMail (IDENTITY below).
const serviceSource = {
  name: "service-source",
  setup(b) {
    b.onLoad({ filter: /apps[\\/]api[\\/]src[\\/].*\.ts$/ }, (args) => {
      // LF: a Windows checkout has CRLF, and some of the changes span lines
      let src = readFileSync(args.path, "utf8").replace(/\r\n/g, "\n");
      let changed = false;
      const call = 'createRequire(import.meta.url)("nodemailer/lib/addressparser")';
      if (src.includes(call)) { src = `import __addressparser from "nodemailer/lib/addressparser/index.js";\n${src.replaceAll(call, "__addressparser")}`; changed = true; }
      const file = relative(join(api, "src"), args.path).split(sep).join("/");
      for (const r of IDENTITY.filter((r) => r.file === file)) {
        if (!src.includes(r.from)) throw new Error(`${file} no longer contains ${r.from}: update IDENTITY in scripts/build.mjs, so the app still names itself Brevduva`);
        src = src.replaceAll(r.from, r.to);
        r.done = true;
        changed = true;
      }
      return changed ? { contents: src, loader: "ts" } : undefined;
    });
  },
};
await build({
  bundle: true, platform: "node", target: "node22", format: "esm", logLevel: "warning", sourcemap: "linked",
  entryPoints: [join(api, "src", "server.ts")],
  outfile: join(dist, "service", "server.mjs"),
  external: ["pg-native"],
  plugins: [serviceSource],
  absWorkingDir: api,
  banner: { js: [
    'import { createRequire as __ncmailRequire } from "node:module";',
    'import { fileURLToPath as __ncmailPath } from "node:url";',
    'import { dirname as __ncmailDir } from "node:path";',
    "const require = __ncmailRequire(import.meta.url);",
    "const __filename = __ncmailPath(import.meta.url);",
    "const __dirname = __ncmailDir(__filename);",
  ].join("\n") },
});
// A module loaded through a require made at run time cannot be bundled and would be missing in the installed app (the
// service only fails when that code runs). The service-source plugin above handles the known case; a new one stops the build here.
const missed = IDENTITY.filter((r) => !r.done);
if (missed.length) throw new Error(`The service no longer has ${missed.map((r) => r.file).join(", ")}: update IDENTITY in scripts/build.mjs`);
const service = readFileSync(join(dist, "service", "server.mjs"), "utf8");
const dynamic = [...service.matchAll(/createRequire\(import\.meta\.url\)\(\s*["'`]([^"'`]+)/g)].map((m) => m[1]);
if (dynamic.length) throw new Error(`The service loads ${dynamic.join(", ")} through createRequire(import.meta.url), which the desktop bundle cannot include. Import it instead (or extend the plugin in scripts/build.mjs).`);
console.log("built dist/");

if (process.argv.includes("--stage")) {
  const stage = join(root, "stage");
  rmSync(stage, { recursive: true, force: true });
  mkdirSync(stage, { recursive: true });
  cpSync(dist, join(stage, "dist"), { recursive: true, filter: (p) => !p.endsWith(".map") });
  writeFileSync(join(stage, "package.json"), JSON.stringify({ name: "brevduva", productName: "Brevduva", version: pkg.version, description: pkg.description, author: pkg.author, homepage: pkg.homepage, license: pkg.license, main: "dist/main.cjs" }, null, 2));
  // resources next to the app (see electron-builder.config.cjs extraResources)
  const res = join(root, "resources");
  rmSync(res, { recursive: true, force: true });
  if (!existsSync(join(web, "index.html"))) throw new Error("The web app is not built: run pnpm --filter @brevduva/ui build");
  cpSync(web, join(res, "web"), { recursive: true });
  cpSync(join(dist, "service"), join(res, "service"), { recursive: true, filter: (p) => !p.endsWith(".map") });
  const plat = process.platform === "win32" ? "windows" : process.platform;
  const pgPkg = `@embedded-postgres/${plat}-${process.arch}`;
  const pgDir = join(dirname(createRequire(join(root, "package.json")).resolve(pgPkg)), "..", "native"); // dist/index.js; package.json is not exported
  // only what the server needs: the programs, their libraries and the share folder (timezones, extensions)
  cpSync(pgDir, join(res, "postgres"), { recursive: true, verbatimSymlinks: true, filter: (p) => !/[\\/](include|doc|man)([\\/]|$)/.test(p) && !p.endsWith("pg-symlinks.json") });
  dedupeLibraries(join(res, "postgres", "lib"));
  console.log("staged stage/ and resources/");
}

/**
 * The PostgreSQL package ships each shared library several times under its versioned names (libicudata.dylib, libicudata.68.dylib,
 * libicudata.68.2.dylib), because npm packages cannot hold symlinks. Keep one copy and link the other names to it (about 150 MB less).
 */
function dedupeLibraries(dir) {
  if (process.platform === "win32") return;
  const byContent = new Map();
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    const st = lstatSync(p);
    if (!st.isFile()) continue;
    const key = `${st.size}:${createHash("sha256").update(readFileSync(p)).digest("hex")}`;
    (byContent.get(key) ?? byContent.set(key, []).get(key)).push(name);
  }
  let saved = 0;
  for (const [key, names] of byContent) {
    if (names.length < 2) continue;
    names.sort((a, b) => b.length - a.length); // the most specific name holds the file
    for (const other of names.slice(1)) { rmSync(join(dir, other)); symlinkSync(names[0], join(dir, other)); saved += Number(key.split(":")[0]); }
  }
  console.log(`linked duplicate libraries: ${(saved / 1e6).toFixed(0)} MB saved`);
}
