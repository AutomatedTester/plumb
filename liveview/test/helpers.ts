import { readFileSync } from "node:fs";
import { join } from "node:path";
import { parseEvents, type Run, type TimelineEvent } from "../src/model.ts";

export const timelines = join(import.meta.dirname, "../../testdata/timelines");

export function fixtureIds(): string[] {
  return (JSON.parse(readFileSync(join(timelines, "index.json"), "utf8")) as { runs: string[] }).runs;
}

export function fixture(id: string): { run: Run; events: TimelineEvent[] } {
  return {
    run: JSON.parse(readFileSync(join(timelines, id, "run.json"), "utf8")) as Run,
    events: parseEvents(readFileSync(join(timelines, id, "events.jsonl"), "utf8")),
  };
}
