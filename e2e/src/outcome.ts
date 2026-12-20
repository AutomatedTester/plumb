// Plumb has three outcomes. A tool error (Plumb itself failed, or the daemon
// answered with a stub) is neither a pass nor a fail of the app under test.
import { PlumbError, PlumbToolError, type ErrorKind, type Stream } from "../../client/ts/src/index.ts";

/** Daemon error kinds that are Plumb's failures, not the app's. */
const TOOL_KINDS: ReadonlySet<ErrorKind> = new Set(["tool_error", "not_implemented", "not_idle"]);

/** The detail of a tool error, or undefined if the error is the app's. */
export function toolErrorOf(error: unknown): string | undefined {
  if (error instanceof PlumbToolError) return error.message;
  if (error instanceof PlumbError && TOOL_KINDS.has(error.kind)) return error.message;
  return undefined;
}

/** Where a failing test's evidence is: its run, and the last frame and tree
 * the run recorded (Plumb records both when an action or check fails). */
export interface Evidence {
  run: string;
  frame?: number;
  tree?: number;
}

/** What evidenceOf reads: a session's run, queried a page at a time. */
export interface Recorded {
  run: string | undefined;
  timeline(options: { streams?: Stream[]; from_seq?: number }): Promise<{ events: { seq: number; stream: string }[]; next_seq?: number }>;
}

/** The last frame of the session's run, and the tree recorded after it. */
export async function evidenceOf(session: Recorded): Promise<Evidence | undefined> {
  if (session.run === undefined) return undefined;
  const evidence: Evidence = { run: session.run };
  let from: number | undefined = 0;
  for (; from !== undefined; ) {
    const page = await session.timeline({ streams: ["frame", "tree"], from_seq: from });
    for (const event of page.events) {
      if (event.stream === "frame") {
        evidence.frame = event.seq;
        delete evidence.tree;
      } else if (event.stream === "tree" && evidence.frame !== undefined) evidence.tree ??= event.seq;
    }
    from = page.next_seq;
  }
  return evidence;
}

/** One line for the test report. `dir` is the kept daemon's directory. */
export function evidenceNote(evidence: Evidence, dir?: string): string {
  const { run, frame, tree } = evidence;
  if (frame === undefined) return `evidence: run ${run} (no frame recorded); set PLUMB_E2E_KEEP to keep its timeline`;
  const events = `frame event ${frame}${tree === undefined ? "" : `, tree event ${tree}`}`;
  const link = `#run=${run}&event=${frame}`;
  return dir === undefined
    ? `evidence: run ${run}, ${events}; set PLUMB_E2E_KEEP to keep its timeline, then open ${link}`
    : `evidence: run ${run}, ${events}; open it with \`plumb view\` in ${dir} at ${link}`;
}
