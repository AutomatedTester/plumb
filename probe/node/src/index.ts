// What an application imports to talk to the service probe. Each call
// reaches the probe Plumb loaded into the process, and does nothing when
// the service runs without Plumb.

import { idleJob, type Job } from "./jobs.ts";
import type { ServiceApi } from "./service.ts";

function api(): ServiceApi | undefined {
  return (globalThis as { __plumbService?: ServiceApi }).__plumbService;
}

/**
 * Declares work the probe cannot see for itself, such as a message the
 * service waits on. The function it returns ends the work. Work declared
 * with the name of one of the service's `periodic` entries in plumb.toml is
 * periodic: settling never waits for it.
 */
export function declare(id: string, detail?: string): () => void {
  return api()?.declare(id, detail) ?? (() => {});
}

/**
 * A job on a queue the service runs, such as a row in a jobs table. Call
 * `queued()` once it is queued, and run it with `run(fn)`: the job is work
 * while queued and while running, recorded at each step, and runs in the
 * trace it was queued in.
 */
export function job(queue: string, kind: string, id: string): Job {
  return api()?.job(queue, kind, id) ?? idleJob(queue, kind, id);
}

/** Whether the service runs under Plumb with its probe connected. */
export function connected(): boolean {
  return api()?.connected ?? false;
}

export type { Job, ServiceApi };
