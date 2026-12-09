// Bundles backend.mjs (and src/postgres.ts, which Node can't run as it is) into legacy/dist/backend.mjs for the spike.
import { build } from "esbuild";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
// and seed.mjs, which fills a data folder with a big mailbox for the heavy-screen tests
await build({
  entryPoints: [join(here, "backend.mjs"), join(here, "seed.mjs")],
  outdir: join(here, "dist"),
  outExtension: { ".js": ".mjs" },
  bundle: true,
  platform: "node",
  target: "node22",
  format: "esm",
  external: ["pg-native"],
  // pg is CommonJS: give the bundle a require() of its own
  banner: { js: "import { createRequire as __cr } from 'node:module'; const require = __cr(import.meta.url);" },
  logLevel: "warning",
});
