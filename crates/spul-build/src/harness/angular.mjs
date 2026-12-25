// Builds a component's harness page with the project's own Angular build, run
// in its workspace. The build is the one `ng build` runs, with the project's
// options in angular.json: only what makes the page its entry is changed, and
// what it makes besides the page's own files is left out.
//
// Exits with 2 for the project's own failure, in words, and with 1 for
// Spul's.
import { existsSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, relative, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";

const { root, out, page, assets, entry, modules, sources, css, workspace: file, project } = JSON.parse(
  readFileSync(0, "utf8"),
);
const end = (code, why) => {
  process.stderr.write(why);
  process.exit(code);
};
const posix = (path) => path.split(sep).join("/");

// Everything is taken from where the project has it, through the package that
// depends on it, so the versions are the ones `ng build` uses.
const own = realpathSync(process.cwd());
const from = (base, ...names) => names.reduce((at, name) => createRequire(at).resolve(name), base);
const start = join(own, "package.json");
let angular;
try {
  let build;
  try {
    build = from(start, "@angular/build/package.json");
  } catch {
    build = from(start, "@angular-devkit/build-angular/package.json", "@angular/build/package.json");
  }
  const load = async (...names) => {
    const loaded = await import(pathToFileURL(from(build, ...names)).href);
    return { ...loaded.default, ...loaded };
  };
  const architect = "@angular-devkit/architect";
  angular = {
    ...(await load("@angular/build")),
    ...(await load(architect)),
    ...(await load(architect + "/node")),
    ...(await load(architect, "@angular-devkit/core")),
    ...(await load(architect, "@angular-devkit/core/node")),
  };
} catch (e) {
  end(1, `the project's Angular build does not load; are its packages installed? ${e.message}`);
}
const { Architect, WorkspaceNodeModulesArchitectHost, buildApplication, createBuilder, logging, schema, workspaces } =
  angular;

const { workspace } = await workspaces.readWorkspace(
  resolve(file),
  workspaces.createWorkspaceHost(new angular.NodeJsSyncHost()),
);
const target = workspace.projects.get(project)?.targets.get("build");
if (!target) end(1, `the project ${project} in ${file} has no build target`);
const APPLICATIONS = ["@angular/build:application", "@angular-devkit/build-angular:application"];
const LIBRARIES = ["@angular/build:ng-packagr", "@angular-devkit/build-angular:ng-packagr"];
const library = LIBRARIES.includes(target.builder);
if (!library && !APPLICATIONS.includes(target.builder)) {
  end(1, `${project} is built by ${target.builder}; Spul builds harness pages with ${APPLICATIONS[0]}`);
}

let failed = [];
// Puts the page's own module in place of the app's main.ts.
const entries = {
  name: "spul:harness-page",
  setup(build) {
    build.onResolve({ filter: /./ }, ({ kind, path }) => {
      if (kind === "entry-point" && build.initialOptions.entryPoints?.main === path) {
        return { path: "the page", namespace: "spul", pluginData: entry };
      }
    });
    build.onResolve({ filter: /^spul:/ }, ({ path }) =>
      path in modules
        ? { path: realpathSync(modules[path]) }
        : // Angular's own plugin takes any path that ends as a script's does for a file.
          { path: `${path} of Spul`, namespace: "spul", pluginData: sources[path] },
    );
    // Beside the project's own files, so that its packages are what they are
    // for the component.
    build.onLoad({ filter: /./, namespace: "spul" }, ({ pluginData }) => ({
      contents: pluginData,
      loader: "js",
      resolveDir: own,
    }));
    build.onEnd((result) => {
      failed = result.errors;
    });
  },
};

const base = (options) => {
  if (options.baseHref !== undefined) return options.baseHref;
  const index = typeof options.index === "object" ? options.index.input : options.index;
  const html = join(own, index || join(workspace.projects.get(project).sourceRoot ?? "src", "index.html"));
  const tag = existsSync(html) && /<base\s[^>]*href\s*=\s*["']?([^"'\s>]*)/i.exec(readFileSync(html, "utf8"));
  return tag ? tag[1] : "/";
};

let href = "/";
const asPage = (options) => {
  if (!library) href = base(options);
  const { styles: minify = true } = typeof options.optimization === "object" ? options.optimization : {};
  const styles = typeof minify === "object" ? minify : { minify };
  const scripts = typeof options.optimization === "object" ? (options.optimization.scripts ?? true) : options.optimization;
  const optimized = options.optimization !== false;
  return {
    ...(library ? { tsConfig: options.tsConfig ?? "tsconfig.json" } : options),
    browser: "src/main.ts",
    // Only what the page reaches is compiled, tests' files included.
    rootFiles: Object.values(modules).filter((f) => /\.[cm]?tsx?$/.test(f)).map((f) => realpathSync(f)),
    index: { input: relative(own, realpathSync(page)), output: "index.html" },
    baseHref: href,
    // Where the page finds its code and what its stylesheets name.
    deployUrl: `${assets}/`,
    styles: [...(library ? [] : (options.styles ?? [])), ...css.map((f) => relative(own, realpathSync(f)))],
    outputPath: { base: realpathSync(out), browser: "site", media: "media" },
    outputHashing: "all",
    // The page has no part of its stylesheets, or of another host's, in it.
    optimization: optimized && {
      scripts: scripts ?? true,
      styles: { ...styles, inlineCritical: false },
      fonts: false,
    },
    statsJson: true,
    deleteOutputPath: false,
    extractLicenses: false,
    progress: false,
    watch: false,
    localize: false,
    budgets: undefined,
    serviceWorker: false,
    subresourceIntegrity: false,
    security: undefined,
    server: undefined,
    ssr: undefined,
    prerender: undefined,
    appShell: undefined,
    outputMode: undefined,
  };
};

class Host extends WorkspaceNodeModulesArchitectHost {
  async loadBuilder() {
    return createBuilder((options, context) => buildApplication(asPage(options), context, { codePlugins: [entries] }));
  }
}

const said = [];
const logger = new logging.Logger("spul");
logger.subscribe(({ level, message }) => {
  if (level === "error" || level === "fatal") said.push(message);
});
const registry = new schema.CoreSchemaRegistry();
registry.addPostTransform(schema.transforms.addUndefinedDefaults);
const architect = new Architect(new Host(workspace, own), registry);

const plain = (text) => String(text).replace(/\x1b\[[0-9;]*m/g, "").trim();
const real = realpathSync(root);
let built;
try {
  const run = await architect.scheduleTarget({ project, target: "build" }, {}, { logger });
  built = await run.result;
  await run.stop();
} catch (e) {
  built = { success: false, error: e.message };
}
if (!built.success) {
  const [first] = failed;
  if (!first) end(2, plain(said.join("\n") || built.error || "the Angular build failed and did not say why"));
  const { location } = first;
  const at = location && posix(relative(real, resolve(own, location.file)));
  end(2, plain(`${location ? `${at}:${location.line}: ` : ""}${first.text}`));
}

// What the build made from code is under the page's own path, where the code
// looks for it. The rest are the project's assets, at the base of its app.
const stats = readdirSync(out).filter((name) => /^(browser-)?stats\.json$/.test(name));
const code = stats.flatMap((name) => Object.keys(JSON.parse(readFileSync(join(out, name), "utf8")).outputs));
stats.forEach((name) => rmSync(join(out, name)));
writeFileSync(join(out, "built.json"), JSON.stringify({ base: href, code }));
process.exit(0);
