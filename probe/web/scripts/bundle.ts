// Writes generated/tree.js: src/tree.ts and what it imports (the Selenium
// atoms) bundled by esbuild into one plain script that defines
// `var __plumbTree` with the module's exports. The daemon embeds the file
// and runs it inside its BiDi preload function.
// Run with `npm run bundle -w probe/web`.

import { writeFileSync, mkdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const HEADER = `// Generated from probe/web/src/tree.ts by \`npm run bundle -w probe/web\`. Do not edit.
// Includes @selenium/atoms (Apache-2.0, https://github.com/SeleniumHQ/selenium).
`;

export async function bundle(): Promise<string> {
  const result = await build({
    entryPoints: [fileURLToPath(new URL("../src/tree.ts", import.meta.url))],
    bundle: true,
    write: false,
    format: "iife",
    globalName: "__plumbTree",
    platform: "browser",
    target: "es2022",
    charset: "utf8",
    legalComments: "inline",
    logLevel: "silent",
  });
  return HEADER + result.outputFiles[0]!.text;
}

if (import.meta.main) {
  mkdirSync(new URL("../generated/", import.meta.url), { recursive: true });
  writeFileSync(new URL("../generated/tree.js", import.meta.url), await bundle());
}
