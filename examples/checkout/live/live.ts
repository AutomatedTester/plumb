// Tries Plumb's skills with a live model:
//
//   ANTHROPIC_API_KEY=... PLUMB_BIN=... node live/live.ts claude [model]
//
// Each run costs money. It writes what it found to target/live/<agent>, and
// exits with 1 when a task was not done and 3 when it could not tell.
import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { HOSTS } from "./hosts.ts";
import { attempt, report, type Result } from "./run.ts";
import { TASKS } from "./tasks.ts";

const LIMIT = 40 * 60_000;

const [name = "", asked] = process.argv.slice(2);
const host = HOSTS[name];
if (!host) {
  console.error(`usage: node live/live.ts <${Object.keys(HOSTS).join("|")}> [model]`);
  process.exit(2);
}
const key = process.env[host.key];
if (!key) {
  console.error(`set ${host.key}`);
  process.exit(2);
}
// Only the agent gets it.
delete process.env[host.key];

const model = asked || host.model;
const out = resolve(import.meta.dirname, "../../../target/live", name);
mkdirSync(out, { recursive: true });

const results: Result[] = [];
for (const task of TASKS) {
  console.log(`${name}: ${task.name}`);
  const result = await attempt(task, { host, key, model, limit: LIMIT });
  results.push(result);
  const file = join(out, task.name.replaceAll(" ", "-"));
  writeFileSync(`${file}.jsonl`, result.transcript);
  writeFileSync(`${file}.diff`, result.diff);
}
const text = report(name, model, results);
writeFileSync(join(out, "report.md"), text);
console.log(text);
const summary = process.env["GITHUB_STEP_SUMMARY"];
if (summary) appendFileSync(summary, text);
if (results.some((r) => r.outcome === "failed")) process.exitCode = 1;
else if (results.some((r) => r.outcome === "unknown")) process.exitCode = 3;
