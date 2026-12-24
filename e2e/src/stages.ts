// The stages `npm test` runs. Each runs even when an earlier one failed:
// a live view broken early fails the simulated stage, but only the real
// daemon's stage names each failing test's first divergence. The run
// fails at the end if any stage failed.
import { spawn } from "node:child_process";
import { realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";

/** One command of the suite, run by the shell from the e2e package. */
export interface Stage {
  name: string;
  command: string;
}

const SUITE = '"suite/**/*.e2e.ts"';

export const STAGES: Stage[] = [
  { name: "lint", command: "npm run lint" },
  { name: "unit and simulated", command: `node --test "test/**/*.test.ts" ${SUITE}` },
  { name: "mock daemon", command: `SPUL_E2E_DAEMON=mock node --test ${SUITE}` },
  { name: "real daemon", command: "npm run e2e:spul" },
  { name: "rung 1", command: "npm run rung1" },
];

/**
 * Runs each stage in turn, whatever the ones before it did, and returns
 * the names of those that failed. A stage that cannot start has failed.
 */
export async function runStages(stages: Stage[], run: (stage: Stage) => Promise<number>): Promise<string[]> {
  const failed: string[] = [];
  for (const stage of stages) {
    let code: number;
    try {
      code = await run(stage);
    } catch {
      code = 1;
    }
    if (code !== 0) failed.push(stage.name);
  }
  return failed;
}

/** Runs a stage's command through the shell, its output passed through. */
function shell(stage: Stage): Promise<number> {
  return new Promise((resolve, reject) => {
    const child = spawn(stage.command, { shell: process.platform === "win32" ? "C:\\Program Files\\Git\\bin\\bash.exe" : true, stdio: "inherit" });
    child.on("error", reject);
    child.on("exit", (code, signal) => resolve(signal ? 1 : (code ?? 1)));
  });
}

/** Whether this file is the one node was asked to run, through any symlink. */
function isMain(): boolean {
  try {
    return realpathSync(process.argv[1] ?? "") === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}

if (isMain()) {
  const failed = await runStages(STAGES, shell);
  if (failed.length > 0) {
    console.error(`e2e: ${failed.length} of ${STAGES.length} stages failed: ${failed.join(", ")}`);
    process.exitCode = 1;
  }
}
