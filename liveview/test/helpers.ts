import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { parseEvents, type DivergeResult, type Run, type TimelineEvent } from "../src/model.ts";

export const timelines = join(import.meta.dirname, "../../testdata/timelines");

export function fixtureIds(): string[] {
  return (JSON.parse(readFileSync(join(timelines, "index.json"), "utf8")) as { runs: string[] }).runs;
}

export function fixture(id: string): { run: Run; events: TimelineEvent[]; divergence?: DivergeResult } {
  const out: { run: Run; events: TimelineEvent[]; divergence?: DivergeResult } = {
    run: JSON.parse(readFileSync(join(timelines, id, "run.json"), "utf8")) as Run,
    events: parseEvents(readFileSync(join(timelines, id, "events.jsonl"), "utf8")),
  };
  const diverge = join(timelines, id, "diverge.json");
  if (existsSync(diverge)) out.divergence = JSON.parse(readFileSync(diverge, "utf8")) as DivergeResult;
  return out;
}
