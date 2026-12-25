// Builds a component's harness page with the project's own Vite, run in the
// component's package. Only what makes the page Vite's entry is changed in
// the project's configuration: how code is compiled is the project's.
//
// Exits with 2 for the project's own failure, in words, and with 1 for
// Spul's.
import { existsSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join, relative } from "node:path";
import { pathToFileURL } from "node:url";

const { root, out, report, assets, entry, modules, sources, config } = JSON.parse(readFileSync(0, "utf8"));
const end = (code, why) => {
  process.stderr.write(why);
  process.exit(code);
};

let vite;
try {
  const found = createRequire(join(process.cwd(), "package.json")).resolve("vite");
  vite = await import(pathToFileURL(found).href);
} catch (e) {
  end(1, `the project's Vite does not load; are its packages installed? ${e.message}`);
}

const ENTRY = "spul:entry";
let base = "/";
const page = {
  name: "spul:harness-page",
  enforce: "pre",
  config: {
    order: "post",
    handler(config) {
      const builds = [(config.build ??= {}), config.environments?.client?.build].filter(Boolean);
      for (const build of builds) {
        // A library's entry, or the app's index.html, gives way to the page.
        delete build.lib;
        delete build.ssr;
        const options = { ...(build.rolldownOptions ?? build.rollupOptions) };
        delete build.rolldownOptions;
        delete build.rollupOptions;
        const output = { ...[options.output].flat()[0] };
        for (const key of ["dir", "file", "name", "format", "globals", "inlineDynamicImports", "preserveModules", "preserveModulesRoot"]) {
          delete output[key];
        }
        // Nothing else gives the page the packages a library leaves out.
        delete options.external;
        delete options.preserveEntrySignatures;
        options.input = { page: ENTRY };
        options.output = {
          ...output,
          entryFileNames: `${assets}/[name]-[hash].js`,
          chunkFileNames: `${assets}/[name]-[hash].js`,
          assetFileNames: `${assets}/[name]-[hash][extname]`,
        };
        Object.assign(build, {
          outDir: out,
          emptyOutDir: false,
          write: true,
          watch: null,
          cssCodeSplit: true,
          [Number(vite.version?.split(".")[0]) >= 8 ? "rolldownOptions" : "rollupOptions"]: options,
        });
      }
    },
  },
  configResolved(config) {
    base = config.base;
  },
  resolveId(id, importer) {
    if (id === ENTRY) return `\0${ENTRY}`;
    if (id in modules) return this.resolve(modules[id], importer, { skipSelf: true });
    // Beside the project's own files, so that its packages and its plugins
    // are what they are for the component.
    if (id in sources) return vite.normalizePath(join(process.cwd(), id.replace(":", "-")));
  },
  load(id) {
    if (id === `\0${ENTRY}`) return entry;
    const own = Object.keys(sources).find((s) => id === vite.normalizePath(join(process.cwd(), s.replace(":", "-"))));
    return own && sources[own];
  },
};

const plain = (text) => String(text).replace(/\x1b\[[0-9;]*m/g, "");
const real = realpathSync(root);
let built;
try {
  built = await vite.build({
    configFile: config ?? undefined,
    logLevel: "silent",
    plugins: [page],
  });
} catch (e) {
  const [first] = e.errors ?? [e];
  const at = first.loc?.file ?? first.id ?? e.id;
  const line = first.loc?.line ? `:${first.loc.line}` : "";
  const file = at && existsSync(at) ? `${relative(real, at).replaceAll("\\", "/")}${line}: ` : "";
  end(2, plain(file + (first.message ?? first)));
}
const chunk = [built].flat()[0].output.find((o) => o.type === "chunk" && o.isEntry);
const css = [...(chunk.viteMetadata?.importedCss ?? [])];
writeFileSync(report, JSON.stringify({ base, entry: chunk.fileName, css }));
// A plugin may have left something open.
process.exit(0);
