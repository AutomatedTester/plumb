// Writes generated/<name>.js from src/<name>.ts for each probe: types
// stripped and `export` dropped, leaving a plain script the daemon wraps in
// its preload function.
// stripTypeScriptTypes is still experimental in Node 22; if a Node update
// changes its output, the up-to-date test says to re-run this.
// Run with `npm run bundle -w probe/web`.

import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

/** The probes the daemon injects, by source file name. */
export const PROBES = ["tree", "idle"] as const;

const header = (name: string) =>
  `// Generated from probe/web/src/${name}.ts by \`npm run bundle -w probe/web\`. Do not edit.\n`;

export function bundle(source: string, name = "tree"): string {
  // Stripping blanks types out in place, so the text of everything else,
  // string and template literals included, is left exactly as written.
  // The probes only export declarations, so dropping the keyword is enough.
  const js = stripTypeScriptTypes(source, { mode: "strip" }).replace(
    /^export (?=(async )?(function|const|let|class) )/gm,
    "",
  );
  return `${header(name)}${js}`;
}

if (import.meta.main) {
  mkdirSync(new URL("../generated/", import.meta.url), { recursive: true });
  for (const name of PROBES) {
    const src = new URL(`../src/${name}.ts`, import.meta.url);
    const out = new URL(`../generated/${name}.js`, import.meta.url);
    writeFileSync(out, bundle(readFileSync(src, "utf8"), name));
  }
}
