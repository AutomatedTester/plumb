// Writes generated/tree.js from src/tree.ts: types stripped and `export`
// dropped, leaving a plain script the daemon wraps in its preload function.
// Run with `npm run bundle -w probe/web`.

import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

const HEADER =
  "// Generated from probe/web/src/tree.ts by `npm run bundle -w probe/web`. Do not edit.\n";

export function bundle(source: string): string {
  const js = stripTypeScriptTypes(source, { mode: "strip" })
    .replace(/^export /gm, "")
    // Stripping leaves blank space where types were; keep the file tidy.
    .replace(/[ \t]+$/gm, "")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  return `${HEADER}${js}\n`;
}

if (import.meta.main) {
  const src = new URL("../src/tree.ts", import.meta.url);
  const out = new URL("../generated/tree.js", import.meta.url);
  mkdirSync(new URL("../generated/", import.meta.url), { recursive: true });
  writeFileSync(out, bundle(readFileSync(src, "utf8")));
}
