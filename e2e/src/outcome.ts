// Plumb has three outcomes. A tool error (Plumb itself failed, or the daemon
// answered with a stub) is neither a pass nor a fail of the app under test.
import { PlumbError, PlumbToolError, type ErrorKind, type Stream } from "../../client/ts/src/index.ts";

/** Daemon error kinds that are not the app's failures: Plumb's own, and
 * capability_denied, which means the session was set up without what the
 * test needs (spec/agents.md). */
const TOOL_KINDS: ReadonlySet<ErrorKind> = new Set(["tool_error", "not_implemented", "not_idle", "capability_denied"]);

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
  return readFrom(session, { run: session.run }, 0);
}

/** Reads the run a page at a time from `from`, keeping the last frame and
 * the first tree after it. A bounded read: it ends with the run's events,
 * or if the daemon's next page would not move forward. */
async function readFrom(session: Recorded, evidence: Evidence, from: number): Promise<Evidence> {
  const page = await session.timeline({ streams: ["frame", "tree"], from_seq: from });
  for (const event of page.events) {
    if (event.stream === "frame") {
      evidence.frame = event.seq;
      delete evidence.tree;
    } else if (event.stream === "tree" && evidence.frame !== undefined) evidence.tree ??= event.seq;
  }
  const next = page.next_seq;
  return next !== undefined && next > from ? readFrom(session, evidence, next) : evidence;
}

/** One line for the test report. `dir` is the repository whose daemon
 * recorded the run, when the suite started that daemon itself. */
export function evidenceNote(evidence: Evidence, dir?: string): string {
  const { run, frame, tree } = evidence;
  if (frame === undefined) return `evidence: run ${run} (no frame recorded)`;
  const events = `frame event ${frame}${tree === undefined ? "" : `, tree event ${tree}`}`;
  // The live view shows the latest frame at or before an event, so the
  // tree's event shows both.
  const link = `#run=${run}&event=${tree ?? frame}`;
  return dir === undefined
    ? `evidence: run ${run}, ${events}; open it in the daemon's live view at ${link}`
    : `evidence: run ${run}, ${events}; open it with \`plumb view\` in ${dir} at ${link}`;
}
