// The probes the suite checks, and how each loads into a service: the
// same small service, written in each probe's language, with the probe
// loaded the way Plumb loads it (spec/services.md, "What Plumb sets in a
// service").

import { fileURLToPath } from "node:url";

export interface ProbeUnderTest {
  /** The runtime, as `[services]` names it. */
  runtime: string;
  /** The program and arguments that start the fixture service. */
  start: string[];
  /** The variables that load the probe, given the service's own. */
  load(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv;
}

const fixtures = new URL("../fixtures/", import.meta.url);

/** The Node.js probe, as built: `--import` added to `NODE_OPTIONS`. */
export const node: ProbeUnderTest = {
  runtime: "node",
  start: [process.execPath, fileURLToPath(new URL("node/app.mjs", fixtures))],
  load(env) {
    const probe = fileURLToPath(import.meta.resolve("@plumb/probe-node/probe"));
    const options = [env.NODE_OPTIONS, `--import=${JSON.stringify(probe)}`].filter(Boolean).join(" ");
    return { ...env, NODE_OPTIONS: options };
  },
};

/**
 * The Python probe: its directory, holding `sitecustomize.py`, first on
 * `PYTHONPATH`.
 */
export const python: ProbeUnderTest = {
  runtime: "python",
  start: [process.env.PLUMB_PYTHON ?? "python3", fileURLToPath(new URL("python/app.py", fixtures))],
  load(env) {
    const probe = fileURLToPath(new URL("../../python/src", import.meta.url));
    const path = [probe, env.PYTHONPATH].filter(Boolean).join(":");
    return { ...env, PYTHONPATH: path };
  },
};

export const probes: ProbeUnderTest[] = [node, python];
