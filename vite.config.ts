import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import { readdir, readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { brotliCompress, constants, gzip } from "node:zlib";

/**
 * Brotli and gzip copies of the hashed assets, written next to them at build time, so the server sends them as they are
 * (@fastify/static preCompressed) instead of compressing the same files again on every request, and at high levels
 * (brotli 11 would add many seconds to the build for about 1% smaller files).
 */
function precompress(): Plugin {
  let outDir = "dist";
  const br = promisify(brotliCompress), gz = promisify(gzip);
  return {
    name: "ncmail-precompress", apply: "build",
    configResolved(c) { outDir = resolve(c.root, c.build.outDir); },
    async writeBundle() {
      const dir = join(outDir, "assets"); // build.assetsDir (the default)
      const files = (await readdir(dir)).filter((f) => /\.(js|css|svg|json|txt)$/.test(f));
      await Promise.all(files.map(async (f) => {
        const raw = await readFile(join(dir, f));
        if (raw.length < 1024) return; // not worth it (and the server does not compress these either)
        const [b, g] = await Promise.all([br(raw, { params: { [constants.BROTLI_PARAM_QUALITY]: 10, [constants.BROTLI_PARAM_SIZE_HINT]: raw.length } }), gz(raw, { level: 9 })]);
        await Promise.all([writeFile(join(dir, f + ".br"), b), writeFile(join(dir, f + ".gz"), g)]);
      }));
    },
  };
}

export default defineConfig({
  plugins: [react(), precompress()],
  server: { port: 5173, proxy: { "/api": "http://127.0.0.1:4000" } },
  build: {
    rolldownOptions: {
      // React and the list virtualiser change far less often than the app: their own chunk stays cached across releases
      output: { codeSplitting: { groups: [{ name: "vendor", test: /[\\/]node_modules[\\/](react|react-dom|scheduler|@tanstack[\\/][^\\/]+)[\\/]/ }] } },
    },
  },
});
