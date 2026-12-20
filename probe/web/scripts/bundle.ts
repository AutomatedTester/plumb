// Writes generated/tree.js from src/tree.ts: types stripped and `export`
// dropped, leaving a plain script the daemon wraps in its preload function.
// stripTypeScriptTypes is still experimental in Node 22; if a Node update
// changes its output, the up-to-date test says to re-run this.
// Run with `npm run bundle -w probe/web`.

import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

const HEADER =
  "// Generated from probe/web/src/tree.ts by `npm run bundle -w probe/web`. Do not edit.\n";

export function bundle(source: string): string {
  // Stripping blanks types out in place, so the text of everything else,
  // string and template literals included, is left exactly as written.
  // tree.ts only exports declarations, so dropping the keyword is enough.
  const js = stripTypeScriptTypes(source, { mode: "strip" }).replace(
    /^export (?=(async )?(function|const|let|class) )/gm,
    "",
  );
  return `${HEADER}${js}`;
}

if (import.meta.main) {
  const src = new URL("../src/tree.ts", import.meta.url);
  const out = new URL("../generated/tree.js", import.meta.url);
  mkdirSync(new URL("../generated/", import.meta.url), { recursive: true });
  writeFileSync(out, bundle(readFileSync(src, "utf8")));
}
