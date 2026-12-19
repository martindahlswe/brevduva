// Module hooks for the component tests: .tsx goes through esbuild (Node strips types from .ts itself but has no JSX),
// and a stylesheet import becomes an empty module. Source maps stay inline, so coverage and stack traces point at the .tsx.
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { fileURLToPath } from "node:url";
import { transformSync } from "esbuild";

registerHooks({
  load(url, context, next) {
    if (url.startsWith("file:") && url.endsWith(".css")) return { format: "module", source: "export default {};", shortCircuit: true };
    if (url.startsWith("file:") && url.endsWith(".tsx")) {
      const file = fileURLToPath(url);
      const { code } = transformSync(readFileSync(file, "utf8"), {
        loader: "tsx", format: "esm", jsx: "automatic", target: "es2023", sourcemap: "inline", sourcefile: file,
      });
      return { format: "module", source: code, shortCircuit: true };
    }
    return next(url, context);
  },
});
