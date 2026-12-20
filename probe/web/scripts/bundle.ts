// Writes generated/<name>.js for each probe: src/<name>.ts and what it
// imports (the tree probe uses the Selenium atoms) bundled by esbuild into
// one plain script that defines `var __plumb<Name>` with the module's
// exports. The daemon embeds the files and runs them inside its BiDi
// preload functions.
// Run with `npm run bundle -w probe/web`.

import { writeFileSync, mkdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

/** The probes the daemon injects, by source file name. */
export const PROBES = ["tree", "idle", "clock"] as const;
export type Probe = (typeof PROBES)[number];

/** The global each probe's bundle defines, such as `__plumbTree`. */
export const globalName = (name: Probe) => `__plumb${name[0]!.toUpperCase()}${name.slice(1)}`;

const ATOMS_NOTICE = `//
// Includes @selenium/atoms, licensed under the Apache License, Version 2.0
// (https://www.apache.org/licenses/LICENSE-2.0; a copy is in
// probe/web/LICENSE.selenium-atoms). Its NOTICE:
//   Copyright 2011-2026 Software Freedom Conservancy
//   Copyright 2004-2011 Selenium committers
`;

const header = (name: Probe) =>
  `// Generated from probe/web/src/${name}.ts by \`npm run bundle -w probe/web\`. Do not edit.\n` +
  (name === "tree" ? ATOMS_NOTICE : "");

export async function bundle(name: Probe = "tree"): Promise<string> {
  const result = await build({
    // Paths in the output are relative to probe/web, wherever this runs from.
    absWorkingDir: fileURLToPath(new URL("..", import.meta.url)),
    entryPoints: [`src/${name}.ts`],
    bundle: true,
    write: false,
    format: "iife",
    globalName: globalName(name),
    platform: "browser",
    target: "es2022",
    charset: "utf8",
    legalComments: "inline",
    logLevel: "silent",
  });
  return header(name) + result.outputFiles[0]!.text;
}

if (import.meta.main) {
  mkdirSync(new URL("../generated/", import.meta.url), { recursive: true });
  for (const name of PROBES) {
    writeFileSync(new URL(`../generated/${name}.js`, import.meta.url), await bundle(name));
  }
}
