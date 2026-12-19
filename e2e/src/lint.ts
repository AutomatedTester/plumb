// The no-guessing lint: Plumb's e2e suite settles through the daemon's idle
// signal, never by sleeping, waiting, retrying or polling. Every suite file
// also declares its one live dependency in its header.
//
//   node e2e/src/lint.ts <dir>    exits 1 and prints file:line findings
import { readFileSync, readdirSync } from "node:fs";
import { join, relative } from "node:path";
import { pathToFileURL } from "node:url";

export interface Finding {
  file: string;
  line: number;
  rule: "live-header" | "sleep" | "wait" | "retry" | "poll";
  text: string;
}

const RULES: [Finding["rule"], RegExp, string][] = [
  ["sleep", /\bset(Timeout|Interval|Immediate)\b|\b(sleep|delay)\s*\(/, "sleeping guesses at timing; act and assert through Plumb, which settles first"],
  ["wait", /\bwait(For\w*|Until)?\s*\(|\bAtomics\.wait\b/, "waiting guesses at timing; Plumb settles before every action and assertion"],
  ["retry", /\bretr(y|ies)\b|\battempts?\b/i, "retries hide flakiness; a deterministic test needs none"],
  ["poll", /\bwhile\s*\(|\bpoll\w*\s*\(/i, "polling is waiting in a loop; let Plumb settle"],
];

const TIMERS_IMPORT = /from\s+["']node:timers(\/promises)?["']|require\(\s*["']node:timers/;

/** Blanks out comments and string contents, keeping line breaks, so rules
 * only see code. */
export function codeOnly(source: string): string {
  let out = "";
  let i = 0;
  const blank = (s: string) => s.replace(/[^\n]/g, " ");
  while (i < source.length) {
    const c = source[i]!;
    const next = source[i + 1];
    if (c === "/" && next === "/") {
      const end = source.indexOf("\n", i);
      const stop = end === -1 ? source.length : end;
      out += blank(source.slice(i, stop));
      i = stop;
    } else if (c === "/" && next === "*") {
      const end = source.indexOf("*/", i + 2);
      const stop = end === -1 ? source.length : end + 2;
      out += blank(source.slice(i, stop));
      i = stop;
    } else if (c === '"' || c === "'" || c === "`") {
      let j = i + 1;
      while (j < source.length && source[j] !== c) j += source[j] === "\\" ? 2 : 1;
      out += c + blank(source.slice(i + 1, j)) + (j < source.length ? c : "");
      i = j + 1;
    } else {
      out += c;
      i++;
    }
  }
  return out;
}

export function lintFile(file: string, source: string): Finding[] {
  const findings: Finding[] = [];
  const header = source.split("\n").filter((l) => l.trim() !== "");
  const comments: string[] = [];
  for (const line of header) {
    if (!line.trimStart().startsWith("//")) break;
    comments.push(line.trim());
  }
  if (!comments.some((l) => /^\/\/ @live \S+: \S/.test(l))) {
    findings.push({ file, line: 1, rule: "live-header", text: "the first comment lines must declare `// @live <dependency>: <why>`" });
  }
  const raw = source.split("\n");
  codeOnly(source)
    .split("\n")
    .forEach((code, index) => {
      if (TIMERS_IMPORT.test(raw[index] ?? "")) {
        findings.push({ file, line: index + 1, rule: "sleep", text: "timers are sleeps; act and assert through Plumb" });
        return;
      }
      for (const [rule, pattern, text] of RULES) {
        if (pattern.test(code)) {
          findings.push({ file, line: index + 1, rule, text });
          return;
        }
      }
    });
  return findings;
}

/** Lints every *.ts file under a directory and counts its tests. */
export function lintDir(dir: string): { findings: Finding[]; files: number; tests: number } {
  const findings: Finding[] = [];
  let files = 0;
  let tests = 0;
  const visit = (path: string) => {
    for (const entry of readdirSync(path, { withFileTypes: true })) {
      const full = join(path, entry.name);
      if (entry.isDirectory()) visit(full);
      else if (entry.name.endsWith(".ts")) {
        const source = readFileSync(full, "utf8");
        files++;
        tests += (codeOnly(source).match(/\btest\s*\(/g) ?? []).length;
        findings.push(...lintFile(relative(process.cwd(), full), source));
      }
    }
  };
  visit(dir);
  return { findings, files, tests };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const dirs = process.argv.slice(2);
  if (dirs.length === 0) {
    console.error("usage: lint.ts <dir>...");
    process.exit(2);
  }
  let failed = false;
  for (const dir of dirs) {
    const { findings, files, tests } = lintDir(dir);
    for (const f of findings) console.error(`${f.file}:${f.line}: ${f.rule}: ${f.text}`);
    failed ||= findings.length > 0;
    console.log(`no-sleep lint: ${dir}: ${files} files, ${tests} tests, ${findings.length} findings`);
  }
  process.exit(failed ? 1 : 0);
}
