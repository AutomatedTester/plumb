// The no-guessing lint: Plumb's e2e suite settles through the daemon's idle
// signal, never by sleeping, waiting, retrying or polling. Every suite file
// also declares its one live dependency in its header.
//
//   node e2e/src/lint.ts <dir or file>...    exits 1 and prints file:line findings
import { readFileSync, readdirSync, statSync } from "node:fs";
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
  ["poll", /\bwhile\s*\(|\bfor\s*\(\s*;\s*;|\bpoll\w*\s*\(/i, "polling is waiting in a loop; let Plumb settle"],
];

/** Static, dynamic or CommonJS loads of Node's timer modules. */
const TIMERS_IMPORT = /(from|import\s*\(|require\s*\()\s*["'](node:)?timers(\/promises)?["']/;

/** Characters after which a `/` starts a regular expression, not a division. */
const BEFORE_REGEX = "(,=:[!&|?{};+-*%<>~^";

/** Blanks out comments, string and regex contents and the text of template
 * literals, keeping line breaks and the code inside `${...}`, so rules only
 * see code. */
export function codeOnly(source: string): string {
  let out = "";
  let i = 0;
  let depth = 0;
  let last = "";
  const templates: number[] = []; // brace depth at each open `${`
  const blank = (s: string) => s.replace(/[^\n]/g, " ");

  /** Reads template text from i up to the closing backtick or the next `${`. */
  const template = () => {
    let j = i;
    while (j < source.length) {
      if (source[j] === "\\") j += 2;
      else if (source[j] === "`") {
        out += blank(source.slice(i, j)) + "`";
        i = j + 1;
        last = "`";
        return;
      } else if (source[j] === "$" && source[j + 1] === "{") {
        out += blank(source.slice(i, j)) + "${";
        i = j + 2;
        templates.push(depth++);
        last = "{";
        return;
      } else j++;
    }
    out += blank(source.slice(i));
    i = source.length;
  };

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
    } else if (c === "`") {
      out += c;
      i++;
      template();
    } else if (c === '"' || c === "'") {
      let j = i + 1;
      while (j < source.length && source[j] !== c && source[j] !== "\n") j += source[j] === "\\" ? 2 : 1;
      out += c + blank(source.slice(i + 1, j)) + (j < source.length ? source[j] : "");
      i = j + 1;
      last = c;
    } else if (c === "/" && (last === "" || BEFORE_REGEX.includes(last))) {
      let j = i + 1;
      let inClass = false;
      while (j < source.length && source[j] !== "\n" && (inClass || source[j] !== "/")) {
        if (source[j] === "\\") j++;
        else if (source[j] === "[") inClass = true;
        else if (source[j] === "]") inClass = false;
        j++;
      }
      out += "/" + blank(source.slice(i + 1, j)) + (j < source.length ? source[j] : "");
      i = j + 1;
      last = "/";
    } else if (c === "}" && templates.length > 0 && templates.at(-1) === depth - 1) {
      templates.pop();
      depth--;
      out += c;
      i++;
      template();
    } else {
      if (c === "{") depth++;
      else if (c === "}") depth--;
      out += c;
      if (!/\s/.test(c)) last = c;
      i++;
    }
  }
  return out;
}

/** Suite files (*.e2e.ts) must also declare their live dependency. */
export function lintFile(file: string, source: string): Finding[] {
  const findings: Finding[] = [];
  if (file.endsWith(".e2e.ts")) {
    const comments: string[] = [];
    for (const line of source.split("\n").filter((l) => l.trim() !== "")) {
      if (!line.trimStart().startsWith("//")) break;
      comments.push(line.trim());
    }
    if (!comments.some((l) => /^\/\/ @live \S+: \S/.test(l))) {
      findings.push({ file, line: 1, rule: "live-header", text: "the first comment lines must declare `// @live <dependency>: <why>`" });
    }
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

/** Lints every *.ts file under a directory (or a single file) that `include`
 * accepts, and counts its tests. */
export function lintDir(dir: string, include: (name: string) => boolean = () => true): { findings: Finding[]; files: number; tests: number } {
  const findings: Finding[] = [];
  let files = 0;
  let tests = 0;
  const visit = (path: string) => {
    for (const entry of readdirSync(path, { withFileTypes: true })) {
      const full = join(path, entry.name);
      if (entry.isDirectory()) visit(full);
      else if (entry.name.endsWith(".ts") && include(entry.name)) {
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
    console.error("usage: lint.ts <dir or file>...");
    process.exit(2);
  }
  let failed = false;
  for (const dir of dirs) {
    const { findings, files, tests } = statSync(dir).isFile()
      ? { findings: lintFile(relative(process.cwd(), dir), readFileSync(dir, "utf8")), files: 1, tests: 0 }
      : lintDir(dir);
    for (const f of findings) console.error(`${f.file}:${f.line}: ${f.rule}: ${f.text}`);
    failed ||= findings.length > 0;
    console.log(`no-sleep lint: ${dir}: ${files} files, ${tests} tests, ${findings.length} findings`);
  }
  process.exit(failed ? 1 : 0);
}
