// The stages `npm test` runs.

/** One command of the suite. */
export interface Stage {
  name: string;
  command: string;
}

export const STAGES: Stage[] = [];

/** Runs each stage in turn and returns the names of those that failed. */
export async function runStages(_stages: Stage[], _run: (stage: Stage) => Promise<number>): Promise<string[]> {
  throw new Error("not written yet");
}
