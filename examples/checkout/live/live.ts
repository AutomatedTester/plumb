// Tries Spul's skills with a live model:
//
//   ANTHROPIC_API_KEY=... SPUL_BIN=... node live/live.ts claude [model]
//
// Each run costs money. It writes what it found to target/live/<agent>, and
// exits with 1 when a task was not done and 3 when it could not tell.
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { HOSTS } from "./hosts.ts";
import { identity, SIGN_IN } from "./identity.ts";
import { attempt, redact, report, untold, type Result } from "./run.ts";
import { TASKS } from "./tasks.ts";

const LIMIT = 30 * 60_000;

if (process.platform === "win32") {
  console.error("live runs need a Unix system");
  process.exit(2);
}

const [name = "", asked] = process.argv.slice(2);
const host = HOSTS[name];
if (!host) {
  console.error(`usage: node live/live.ts <${Object.keys(HOSTS).join("|")}> [model]`);
  process.exit(2);
}
function cannotTell(error: unknown): never {
  console.error(String(error));
  process.exit(3);
}

const key = process.env[host.key]?.trim() ?? "";
const signedIn = key === "" && name === "claude" ? await identity(process.env).catch(cannotTell) : undefined;
if (key === "" && !signedIn) {
  console.error(`set ${host.key}`);
  process.exit(2);
}
if (signedIn) process.once("exit", signedIn.stop);
// Only the agent gets them.
for (const variable of [host.key, ...SIGN_IN]) delete process.env[variable];

const model = asked || host.model;
const out = resolve(import.meta.dirname, "../../../target/live", name);
mkdirSync(out, { recursive: true });

const results: Result[] = [];
for (const task of TASKS) {
  console.log(`${name}: ${task.name}`);
  // The last task may have used the one there is.
  await signedIn?.renew().catch((e: unknown) => console.error(String(e)));
  const result = await attempt(task, { host, key, model, limit: LIMIT, ...(signedIn ? { signIn: signedIn.variables } : {}) }).catch((error: unknown) => untold(task, error));
  results.push(result);
  const file = join(out, task.name.replaceAll(" ", "-"));
  writeFileSync(`${file}.jsonl`, result.transcript);
  writeFileSync(`${file}.diff`, result.diff);
  // After each one, so that the next cannot lose it.
  const text = redact(report(name, model, results), key);
  writeFileSync(join(out, "report.md"), text);
  const summary = process.env["GITHUB_STEP_SUMMARY"];
  if (summary) writeFileSync(summary, text);
}
console.log(redact(report(name, model, results), key));
if (results.some((r) => r.outcome === "failed")) process.exitCode = 1;
else if (results.some((r) => r.outcome === "unknown")) process.exitCode = 3;
