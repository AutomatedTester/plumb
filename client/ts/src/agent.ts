// A scripted agent: it closes one unexercised finding of graph.gaps the way
// an agent would (spec/agents.md), with a script in place of a model. It
// follows the finding's next call into a session, lets the script drive
// the app, promotes the session to a test, runs the affected tests and
// asks for the gaps again.
import { readAll } from "./handles.ts";
import type { GapFinding, NextCall, RunResult, SessionForkParams, SessionPromoteResult } from "./protocol.ts";
import { Session, type Caller } from "./session.ts";

export interface Script {
  /** The revision to compare against, as graph.gaps takes it. */
  base?: string;
  /** Which finding to close; the first one listed when absent. */
  pick?: (finding: GapFinding) => boolean;
  /** Drives the app so the finding's element or transition is exercised. */
  exercise: (session: Session, finding: GapFinding) => Promise<void>;
  /** The promoted test's name. */
  name: (finding: GapFinding) => string;
  /** Where the promoted test goes; beside its package's suites when absent. */
  path?: string;
  /** The test a session is started for when the finding names no session
   * call to start from. */
  test?: string;
}

export interface Closed {
  finding: GapFinding;
  /** The run and event the session was forked from, when it was. */
  from: { run: string; seq: number } | undefined;
  promoted: SessionPromoteResult;
  /** The promoted test's item in the test run; absent when it did not run. */
  test: RunResult["items"][number] | undefined;
  /** The promoted test passed and graph.gaps no longer lists the finding. */
  closed: boolean;
}

/** Closes one unexercised finding, end to end. Throws what the script or
 * the daemon throws; the session ends whatever happens. */
export async function closeFinding(caller: Caller, script: Script): Promise<Closed> {
  const first = await unexercised(caller, script.base);
  const finding = first.findings.find(script.pick ?? (() => true));
  if (finding === undefined) throw new Error(`graph.gaps lists no unexercised finding to close against ${first.base}`);

  const session = await start(caller, finding.next, script.test);
  let promoted: SessionPromoteResult;
  try {
    await script.exercise(session, finding);
    const options = script.path === undefined ? {} : { path: script.path };
    promoted = await session.promote(script.name(finding), options);
  } finally {
    await session.end();
  }

  const run = await caller.call("test.run", { selection: "affected" });
  const items = [...run.items, ...(await readAll<RunResult["items"][number]>(caller, run.handles ?? []))];
  const test = items.find((item) => item.name === promoted.test);
  // The same base the first answer resolved to, so the two lists compare.
  const after = await unexercised(caller, first.base);
  const listed = after.findings.some((f) => f.id === finding.id);
  return { finding, from: session.from, promoted, test, closed: test?.outcome === "pass" && !listed };
}

/** The whole unexercised list against `base`, and the commit it resolved to. */
async function unexercised(caller: Caller, base: string | undefined): Promise<{ base: string; findings: GapFinding[] }> {
  const params = base === undefined ? { lists: ["unexercised" as const] } : { base, lists: ["unexercised" as const] };
  const reply = await caller.call("graph.gaps", params);
  const rest = await readAll<GapFinding>(caller, reply.handles);
  return { base: reply.base, findings: [...(reply.unexercised ?? []), ...rest] };
}

/** A session from the finding's first session call, else a new one for `test`. */
function start(caller: Caller, next: NextCall[], test: string | undefined): Promise<Session> {
  const call = next.find((c) => c.method === "session.fork" || c.method === "session.new");
  if (call?.method === "session.fork") return Session.fork(caller, call.params as unknown as SessionForkParams);
  if (call?.method === "session.new") return Session.start(caller, call.params ?? {});
  return Session.start(caller, test === undefined ? {} : { test });
}
