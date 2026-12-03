// Builds the desktop app into dist/: the Electron main and preload scripts, and the NCMail service bundled into one file.
// With --stage it also lays out stage/ for electron-builder: a package.json without dependencies (everything is bundled),
// the build output, the web app and the PostgreSQL binaries for this platform.
import { build } from "esbuild";
import { cpSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..");
const api = join(root, "ncmail", "apps", "api");
const web = join(root, "ncmail", "apps", "web", "dist");
const dist = join(root, "dist");
const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
rmSync(dist, { recursive: true, force: true });

const electronCommon = { bundle: true, platform: "node", target: "node22", format: "cjs", external: ["electron"], sourcemap: "linked", logLevel: "warning" };
await build({ ...electronCommon, entryPoints: [join(root, "src", "main.ts")], outfile: join(dist, "main.cjs"), external: ["electron", "pg-native"] });
await build({ ...electronCommon, entryPoints: [join(root, "src", "preload.ts")], outfile: join(dist, "preload.cjs"), sourcemap: false });

// The service: ESM (it awaits at the top level). Bundled CommonJS dependencies still expect require/__dirname, given here.
// It loads nodemailer's address parser through createRequire(import.meta.url), which a bundler cannot follow: make it an import.
const addressparser = {
  name: "addressparser",
  setup(b) {
    b.onLoad({ filter: /apps[\\/]api[\\/]src[\\/].*\.ts$/ }, (args) => {
      let src = readFileSync(args.path, "utf8");
      const call = 'createRequire(import.meta.url)("nodemailer/lib/addressparser")';
      if (!src.includes(call)) return undefined;
      src = `import __addressparser from "nodemailer/lib/addressparser/index.js";\n${src.replaceAll(call, "__addressparser")}`;
      return { contents: src, loader: "ts" };
    });
  },
};
await build({
  bundle: true, platform: "node", target: "node22", format: "esm", logLevel: "warning", sourcemap: "linked",
  entryPoints: [join(api, "src", "server.ts")],
  outfile: join(dist, "service", "server.mjs"),
  external: ["pg-native"],
  plugins: [addressparser],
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
// service only fails when that code runs). The addressparser plugin above handles the known case; a new one stops the build here.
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
  // resources next to the app (see electron-builder.yml extraResources)
  const res = join(root, "resources");
  rmSync(res, { recursive: true, force: true });
  if (!existsSync(join(web, "index.html"))) throw new Error("The web app is not built: run pnpm --filter @ncmail/web build");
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
