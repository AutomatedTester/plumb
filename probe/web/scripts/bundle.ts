// Writes generated/tree.js: src/tree.ts and what it imports (the Selenium
// atoms) bundled by esbuild into one plain script that defines
// `var __plumbTree` with the module's exports. The daemon embeds the file
// and runs it inside its BiDi preload function.
// Run with `npm run bundle -w probe/web`.

import { writeFileSync, mkdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const HEADER = `// Generated from probe/web/src/tree.ts by \`npm run bundle -w probe/web\`. Do not edit.
//
// Includes @selenium/atoms, licensed under the Apache License, Version 2.0
// (https://www.apache.org/licenses/LICENSE-2.0; a copy is in
// probe/web/LICENSE.selenium-atoms). Its NOTICE:
//   Copyright 2011-2026 Software Freedom Conservancy
//   Copyright 2004-2011 Selenium committers
`;

export async function bundle(): Promise<string> {
  const result = await build({
    // Paths in the output are relative to probe/web, wherever this runs from.
    absWorkingDir: fileURLToPath(new URL("..", import.meta.url)),
    entryPoints: ["src/tree.ts"],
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
