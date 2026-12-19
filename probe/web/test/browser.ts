// Test harness: loads src/tree.ts into a real Chromium page and reads the
// tree back. The probe only ever runs in Chromium, so its tests do too.
//
// Chromium is found from PLUMB_CHROMIUM, then the Playwright cache at
// /opt/pw-browsers, then an installed Google Chrome (as on GitHub's
// ubuntu-latest runners). No browser is a test failure, never a skip.

import { existsSync, readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { chromium, type Browser, type Page } from "playwright-core";
import type { ProbeMessage, TreeNode } from "../src/tree.ts";

const PW_CHROMIUM = "/opt/pw-browsers/chromium";

export async function launch(): Promise<Browser> {
  const env = process.env["PLUMB_CHROMIUM"];
  if (env) return chromium.launch({ executablePath: env });
  if (existsSync(PW_CHROMIUM)) return chromium.launch({ executablePath: PW_CHROMIUM });
  return chromium.launch({ channel: "chrome" });
}

const source = stripTypeScriptTypes(
  readFileSync(new URL("../src/tree.ts", import.meta.url), "utf8"),
);

declare global {
  interface Window {
    __probe: { snapshot(): { version: number; root: TreeNode }; hitTest(x: number, y: number): string | null };
    __sent: ProbeMessage[];
    __lib: Record<string, unknown>;
  }
}

/** Loads `html` into a fresh 800x600 page and starts the tree probe on it. */
export async function open(browser: Browser, html: string): Promise<Page> {
  const page = await browser.newPage({ viewport: { width: 800, height: 600 } });
  await page.setContent(html);
  await page.addScriptTag({
    type: "module",
    content: `${source}
window.__sent = [];
window.__lib = { diffTrees, applyDiff };
window.__probe = createTreeProbe(document, (m) => window.__sent.push(m));`,
  });
  await page.waitForFunction(() => window.__probe !== undefined, null, { timeout: 5000 });
  return page;
}

export async function snapshot(page: Page): Promise<{ version: number; root: TreeNode }> {
  return page.evaluate(() => window.__probe.snapshot());
}

/** One line per node: role "name" = "value" [states] {actions}. */
export function outline(node: TreeNode, depth = 0): string {
  let line = `${"  ".repeat(depth)}${node.role} ${JSON.stringify(node.name)}`;
  if (node.value !== undefined) line += ` = ${JSON.stringify(node.value)}`;
  if (node.states.length) line += ` [${node.states.join(" ")}]`;
  if (node.actions.length) line += ` {${node.actions.join(" ")}}`;
  return [line, ...node.children.map((c) => outline(c, depth + 1))].join("\n");
}

/** The outline of the page's tree, without the document line. */
export async function tree(browser: Browser, html: string): Promise<string> {
  const page = await open(browser, html);
  try {
    const { root } = await snapshot(page);
    return root.children.map((c) => outline(c)).join("\n");
  } finally {
    await page.close();
  }
}

/** Waits until the probe has sent at least `n` messages, then returns them. */
export async function messages(page: Page, n: number): Promise<ProbeMessage[]> {
  await page.waitForFunction((n) => window.__sent.length >= n, n, { timeout: 5000 });
  return page.evaluate(() => window.__sent);
}

/** Finds the first node matching role and name, depth first. */
export function find(node: TreeNode, role: string, name: string): TreeNode | undefined {
  if (node.role === role && node.name === name) return node;
  for (const c of node.children) {
    const f = find(c, role, name);
    if (f) return f;
  }
  return undefined;
}
