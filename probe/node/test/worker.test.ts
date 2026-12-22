// A worker thread shares its process's pid, and Node.js runs `--import`
// in it too: only the main thread's probe connects, so a worker's never
// takes the place of the process's connection.

import { test } from "node:test";
import assert from "node:assert/strict";
import { Worker } from "node:worker_threads";

const service = new URL("../src/service.ts", import.meta.url).href;

test("the probe in a worker thread does not connect", async () => {
  const code = `
    import { parentPort } from "node:worker_threads";
    const { start } = await import(${JSON.stringify(service)});
    let tried = false;
    const probe = await start({
      env: { PLUMB_PROBE_URL: "ws://127.0.0.1:9/probe", PLUMB_PROBE_TOKEN: "t", PLUMB_SERVICE: "cart" },
      connect: () => { tried = true; throw new Error("no daemon here"); },
    });
    parentPort.postMessage({ probe: probe === undefined, tried });
  `;
  const worker = new Worker(new URL(`data:text/javascript,${encodeURIComponent(code)}`));
  const answer = await new Promise((resolve, reject) => {
    worker.once("message", resolve);
    worker.once("error", reject);
  });
  await worker.terminate();
  assert.deepEqual(answer, { probe: true, tried: false });
});
