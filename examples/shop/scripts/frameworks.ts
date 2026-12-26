/**
 * The table of supported frameworks in docs/frameworks.md, from what CI ran.
 *
 * Each CI job that tests a shop or the server samples records what it tested
 * once it has passed: the framework, the versions that were installed, the
 * system and the browser. A last job compares those records with the table,
 * so the table claims all that was tested and nothing that was not.
 *
 *     node scripts/frameworks.ts record --out DIR --os linux --browser chrome shop-next
 *     node scripts/frameworks.ts check --results DIR --when change
 *     node scripts/frameworks.ts write --results DIR --when change
 */
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

/** What the table says about a project beside where it was tested. */
interface Project {
  /** The framework's name, and the package its version is read from. */
  framework: string;
  package: string;
  /** What else a reader looks for: names, and the packages they come from. */
  with: Record<string, string>;
  /** The runner of the project's own tests; without a package, by name only. */
  tests: { name: string; package?: string };
  /** What is done in another way on Windows, and why. */
  windows?: string;
}

const vitest = { name: "Vitest", package: "vitest" };
const pytest = { name: "pytest", package: "pytest" };

/** Every shop and sample, by its name in the build, in the table's order. */
export const projects: Record<string, Project> = {
  "shop-next": { framework: "Next.js", package: "next", with: { React: "react", Drizzle: "drizzle-orm", "pg-boss": "pg-boss" }, tests: vitest },
  "shop-nuxt": { framework: "Nuxt", package: "nuxt", with: { Vue: "vue", Drizzle: "drizzle-orm", "pg-boss": "pg-boss" }, tests: vitest },
  "shop-react": { framework: "React", package: "react", with: { Vite: "vite", "React Router": "react-router", "TanStack Query": "@tanstack/react-query" }, tests: vitest },
  "shop-vue": { framework: "Vue", package: "vue", with: { Vite: "vite", "Vue Router": "vue-router", Pinia: "pinia" }, tests: vitest },
  "shop-angular": { framework: "Angular", package: "@angular/core", with: { "Angular Material": "@angular/material", RxJS: "rxjs" }, tests: vitest },
  "shop-rails": {
    framework: "Rails",
    package: "rails",
    with: { Turbo: "turbo-rails", "Solid Queue": "solid_queue" },
    tests: { name: "Minitest", package: "minitest" },
    windows: "Rails runs its own tests in one process, as Windows cannot fork.",
  },
  "shop-django": {
    framework: "Django",
    package: "django",
    with: { htmx: "django-htmx", Gunicorn: "gunicorn" },
    tests: { name: "Django's own" },
    windows: "Django runs behind Uvicorn, as Gunicorn does not run there.",
  },
  "shop-fastapi": { framework: "FastAPI", package: "fastapi", with: { SQLModel: "sqlmodel", Procrastinate: "procrastinate" }, tests: pytest },
  "sample-express": { framework: "Express", package: "express", with: { pg: "pg" }, tests: { name: "node:test" } },
  "sample-nest": { framework: "NestJS", package: "@nestjs/core", with: { TypeORM: "typeorm" }, tests: vitest },
  "sample-flask": { framework: "Flask", package: "flask", with: { SQLAlchemy: "sqlalchemy" }, tests: pytest },
};

const systems = ["linux", "windows"] as const;
const browsers = ["chrome", "firefox"] as const;
type Place = `${(typeof systems)[number]} ${(typeof browsers)[number]}`;
const places = systems.flatMap((os) => browsers.map((b): Place => `${os} ${b}`));

export type When = "change" | "night";
const words: Record<When, string> = { change: "each change", night: "each night" };
const NOT_RUN = "not tested";

/** What one job tested, and that it passed: only a job that did writes one. */
export interface Ran {
  project: string;
  place: Place;
  /** An older major version than the project's own. */
  previous: boolean;
  /** Installed versions by package. */
  versions: Record<string, string>;
}

/** Where a project's files are, from the root of the repository. */
export function directory(project: string): string {
  return project.startsWith("sample-") ? `probe/conformance/samples/${project.slice("sample-".length)}` : `examples/${project}`;
}

/** The version of a package that is installed for the project in `dir`. */
export function installed(dir: string, name: string): string | undefined {
  // Node.js looks in each directory above too: a workspace's packages are at its root.
  for (let at = dir; ; at = dirname(at)) {
    const file = join(at, "node_modules", name, "package.json");
    if (existsSync(file)) return JSON.parse(readFileSync(file, "utf8")).version;
    if (dirname(at) === at) break;
  }
  const venv = join(dir, ".venv");
  const lib = join(venv, "lib");
  const packages = existsSync(lib)
    ? readdirSync(lib)
        .filter((d) => d.startsWith("python"))
        .map((d) => join(lib, d, "site-packages"))
    : [];
  for (const site of [...packages, join(venv, "Lib", "site-packages")].filter((d) => existsSync(d))) {
    const wanted = name.toLowerCase().replaceAll(/[-_.]+/g, "_");
    for (const entry of readdirSync(site)) {
      const [, found, version] = /^(.+?)-([^-]+)\.dist-info$/.exec(entry) ?? [];
      if (found?.toLowerCase().replaceAll(/[-_.]+/g, "_") === wanted) return version;
    }
  }
  // Bundler installs exactly what the lockfile says.
  const lock = join(dir, "Gemfile.lock");
  if (!existsSync(lock)) return undefined;
  const escaped = name.replaceAll(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`^ {4}${escaped} \\(([0-9][^)-]*)`, "m").exec(readFileSync(lock, "utf8"))?.[1];
}

/** Reads what a job just tested from what is installed under `root`. */
export function record(root: string, project: string, place: Place, previous: boolean): Ran {
  const about = projects[project];
  if (!about) throw new Error(`scripts/frameworks.ts does not know ${project}: add it to \`projects\``);
  if (!places.includes(place)) throw new Error(`the table has no column for ${place}`);
  const dir = join(root, directory(project));
  const versions: Record<string, string> = {};
  for (const name of [about.package, ...Object.values(about.with), about.tests.package].filter((n) => n !== undefined)) {
    const version = installed(dir, name);
    // Some are for one system only, such as a server that does not run on Windows.
    if (version) versions[name] = version;
  }
  if (!versions[about.package]) throw new Error(`${about.package} is not installed in ${directory(project)}`);
  return { project, place, previous, versions };
}

/** A version as the table gives it, so that a patch release changes nothing. */
function short(version: string): string {
  return version.split(".").slice(0, 2).join(".");
}

interface Row {
  project: string;
  previous: boolean;
  version: string;
  with: string;
  tests: string;
  places: Record<string, string>;
}

const columns = ["Framework", "Version", "With", "Its own tests", ...places.map(title)];
const PREVIOUS = " (previous)";

function title(place: Place): string {
  const [os, browser] = place.split(" ").map((w) => w[0]!.toUpperCase() + w.slice(1));
  return `${os}, ${browser}`;
}

const id = (row: { project: string; previous: boolean }) => `${row.project}${row.previous ? PREVIOUS : ""}`;

const BEGIN = "<!-- From what CI ran, by examples/shop/scripts/frameworks.ts: do not edit. -->";
const END = "<!-- The end of what CI ran. -->";

function between(doc: string): [string, string, string] {
  const [begin, end] = [doc.indexOf(BEGIN), doc.indexOf(END)];
  if (begin < 0 || end < begin) throw new Error("docs/frameworks.md has lost the marks around its table");
  return [doc.slice(0, begin + BEGIN.length), doc.slice(begin + BEGIN.length, end), doc.slice(end)];
}

function parse(table: string): Row[] {
  const lines = table.split("\n").filter((l) => l.startsWith("|"));
  return lines.slice(2).map((line) => {
    const cells = line.split("|").slice(1, -1).map((c) => c.trim());
    const [framework, version, others, tests, ...where] = cells;
    const project = Object.keys(projects).find((p) => projects[p]!.framework === framework);
    if (!project || where.length !== places.length) throw new Error(`docs/frameworks.md has a row this script did not write: ${line}`);
    return {
      project,
      previous: version!.endsWith(PREVIOUS),
      version: version!.replace(PREVIOUS, ""),
      with: others!,
      tests: tests!,
      places: Object.fromEntries(places.map((p, i) => [p, where[i]!])),
    };
  });
}

const onWindows = (row: Row) => places.some((p) => p.startsWith("windows") && row.places[p] !== NOT_RUN);

function print(rows: Row[]): string {
  const order = Object.keys(projects);
  const sorted = rows.toSorted((a, b) => order.indexOf(a.project) - order.indexOf(b.project) || Number(a.previous) - Number(b.previous));
  const line = (cells: string[]) => `| ${cells.join(" | ")} |`;
  const table = [
    line(columns),
    line(columns.map(() => "---")),
    ...sorted.map((r) =>
      line([projects[r.project]!.framework, r.version + (r.previous ? PREVIOUS : ""), r.with, r.tests, ...places.map((p) => r.places[p]!)]),
    ),
  ];
  const windows = [...new Set(sorted.filter(onWindows).map((r) => projects[r.project]!.windows))].filter((w) => w !== undefined);
  const notes = windows.length ? ["", "On Windows:", "", ...windows.map((w) => `- ${w}`)] : [];
  return `\n\n${[...table, ...notes].join("\n")}\n\n`;
}

/**
 * The document with its table brought to what `ran` says. `when` says how
 * often the jobs run that wrote it, and `kinds` which projects they test:
 * what other jobs vouch for stays as it is.
 */
export function update(doc: string, ran: Ran[], when: When, kinds: string[] = ["shop", "sample"]): string {
  if (ran.length === 0) throw new Error("no job recorded what it tested, so there is nothing to compare the table with");
  const [before, table, after] = between(doc);
  const rows = new Map(parse(table).map((r) => [id(r), r]));
  for (const row of rows.values()) {
    if (!kinds.some((k) => row.project.startsWith(`${k}-`))) continue;
    for (const place of places) if (row.places[place] === words[when]) row.places[place] = NOT_RUN;
  }
  // The words of a row come from its first column that was tested, as systems
  // differ in what they install. Last column first, so that the first wins.
  for (const r of ran.toSorted((a, b) => places.indexOf(b.place) - places.indexOf(a.place))) {
    const about = projects[r.project];
    if (!about) throw new Error(`a job recorded ${r.project}, which scripts/frameworks.ts does not know`);
    const row = rows.get(id(r));
    const versions = r.versions;
    if (row && places.findIndex((p) => row.places[p] !== NOT_RUN) < places.indexOf(r.place) && places.some((p) => row.places[p] !== NOT_RUN)) {
      row.places[r.place] = words[when];
      continue;
    }
    rows.set(id(r), {
      project: r.project,
      previous: r.previous,
      version: short(versions[about.package]!),
      with: Object.entries(about.with)
        .filter(([, name]) => versions[name])
        .map(([label, name]) => `${label} ${short(versions[name]!)}`)
        .join(", "),
      tests: about.tests.package && versions[about.tests.package] ? `${about.tests.name} ${short(versions[about.tests.package]!)}` : about.tests.name,
      places: { ...(row?.places ?? Object.fromEntries(places.map((p) => [p, NOT_RUN]))), [r.place]: words[when] },
    });
  }
  const tested = [...rows.values()].filter((r) => places.some((p) => r.places[p] !== NOT_RUN));
  return before + print(tested) + after;
}

function results(dir: string): Ran[] {
  return readdirSync(dir, { recursive: true, encoding: "utf8" })
    .filter((f) => f.endsWith(".json"))
    .map((f) => JSON.parse(readFileSync(join(dir, f), "utf8")) as Ran);
}

function main(args: string[]): number {
  const { values, positionals } = parseArgs({
    args,
    allowPositionals: true,
    options: {
      out: { type: "string" },
      os: { type: "string" },
      browser: { type: "string" },
      previous: { type: "boolean", default: false },
      results: { type: "string" },
      when: { type: "string", default: "change" },
      kind: { type: "string", multiple: true, default: ["shop", "sample"] },
    },
  });
  const root = fileURLToPath(new URL("../../..", import.meta.url));
  const [command, ...names] = positionals;
  if (command === "record" && values.out) {
    // The server samples are tested together, so no names mean each that is there.
    const tested = names.length ? names : Object.keys(projects).filter((p) => p.startsWith("sample-") && existsSync(join(root, directory(p))));
    mkdirSync(values.out, { recursive: true });
    for (const name of tested) {
      const ran = record(root, name, `${values.os} ${values.browser}` as Place, values.previous);
      writeFileSync(join(values.out, `${name}-${values.os}-${values.browser}${values.previous ? "-previous" : ""}.json`), JSON.stringify(ran, null, 2));
      console.log(`${name}: ${Object.entries(ran.versions).map((v) => v.join(" ")).join(", ")}`);
    }
    return 0;
  }
  if ((command === "check" || command === "write") && values.results && (values.when === "change" || values.when === "night")) {
    const file = join(root, "docs/frameworks.md");
    const doc = readFileSync(file, "utf8").replaceAll("\r\n", "\n");
    const wanted = update(doc, results(values.results), values.when, values.kind);
    if (command === "write") writeFileSync(file, wanted);
    else if (wanted !== doc) {
      console.error(`docs/frameworks.md does not say what CI ran. What belongs between its marks:\n${between(wanted)[1]}`);
      return 1;
    }
    return 0;
  }
  console.error("usage: frameworks.ts record --out DIR --os OS --browser BROWSER [--previous] [NAME...]\n       frameworks.ts check|write --results DIR --when change|night [--kind shop|sample]");
  return 2;
}

if (import.meta.main) process.exitCode = main(process.argv.slice(2));
