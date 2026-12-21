// A simulated daemon, the e2e suite's default target.
// It plays the daemon, the browser and the live view in one process:
// app.open renders the live view for the URL's #run=&event= deep link over
// testdata/timelines, and locators resolve against the view's semantic
// outline by role and name, as the real daemon will against Chromium. Taps
// dispatch the element's own click message, so the suite exercises the live
// view's real behaviour.
//
// It is a test double, not a second implementation: no settling, no frames,
// no timeline.
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import {
  PlumbError,
  type AssertResult,
  type Candidate,
  type Caller,
  type ErrorKind,
  type EventMatcher,
  type Locator,
  type Method,
  type Methods,
} from "../../client/ts/src/index.ts";
import { find, outline, type AxNode } from "../../liveview/src/outline.ts";
import { initial, loaded, parseHash, render, update, type State } from "../../liveview/src/view.ts";
import { parseEvents, type DivergeResult, type Run } from "../../liveview/src/model.ts";

export const TIMELINES = join(import.meta.dirname, "../../testdata/timelines");

const CODES: Record<ErrorKind, number> = {
  parse_error: -32700,
  invalid_request: -32600,
  method_not_found: -32601,
  invalid_params: -32602,
  tool_error: -32000,
  not_implemented: -32001,
  ambiguous: -32010,
  not_found: -32011,
  not_actionable: -32012,
  not_idle: -32013,
  capability_denied: -32014,
};

function fail(kind: ErrorKind, message: string, candidates: Candidate[] = []): never {
  throw new PlumbError({ code: CODES[kind], message, data: { kind, candidates, next: [{ method: "tree.get" }] } });
}

function describe(locator: Locator): string {
  const self = "handle" in locator ? `handle "${locator.handle}"` : `${locator.role}${locator.name === undefined ? "" : ` "${locator.name}"`}`;
  return locator.within ? `${self} in ${describe(locator.within)}` : self;
}

const same = (a: unknown, b: unknown): boolean => JSON.stringify(a) === JSON.stringify(b);

export class SimDaemon implements Caller {
  readonly #timelines: string;
  #state: State = initial();
  #version = 1;
  #session = 0;
  /** Sessions that have ended. */
  #ended = new Set<string>();
  readonly #actions: Locator[] = [];

  constructor(timelines: string = TIMELINES) {
    this.#timelines = timelines;
  }

  #read(path: string): string {
    return readFileSync(join(this.#timelines, path), "utf8");
  }

  #runs(): Run[] {
    const index = JSON.parse(this.#read("index.json")) as { runs: string[] };
    return index.runs.map((id) => JSON.parse(this.#read(join(id, "run.json"))) as Run);
  }

  #load(id: string): void {
    const run = this.#state.runs.find((r) => r.id === id);
    if (!run) {
      this.#state = { ...this.#state, error: `No run named ${id}` };
      return;
    }
    const diverge = join(this.#timelines, id, "diverge.json");
    const divergence = existsSync(diverge) ? (JSON.parse(this.#read(join(id, "diverge.json"))) as DivergeResult) : undefined;
    this.#state = loaded(this.#state, run, parseEvents(this.#read(join(id, "events.jsonl"))), divergence);
  }

  #tree(): AxNode {
    return outline(render(this.#state, (hash) => `timelines/blobs/${hash.slice(7)}`));
  }

  #candidates(nodes: AxNode[]): Candidate[] {
    return nodes.map((n, i) => ({ node: `ax${i}`, locator: { role: n.role, name: n.name } }));
  }

  /** Exactly one node, or the daemon's not_found / ambiguous errors. */
  #one(locator: Locator): AxNode {
    const found = find(this.#tree(), locator);
    if (found.length === 0) fail("not_found", `no ${describe(locator)}`);
    if (found.length > 1) fail("ambiguous", `${found.length} elements match ${describe(locator)}`, this.#candidates(found));
    return found[0]!;
  }

  call<M extends Method>(method: M, params: Methods[M]["params"]): Promise<Methods[M]["result"]> {
    try {
      return Promise.resolve(this.#dispatch(method, params) as Methods[M]["result"]);
    } catch (e) {
      return Promise.reject(e as Error);
    }
  }

  #dispatch(method: Method, params: unknown): unknown {
    // Like the daemon, a session that has ended is unknown.
    const session = (params as { session?: unknown } | undefined)?.session;
    if (typeof session === "string" && this.#ended.has(session)) {
      fail("not_found", `no session ${JSON.stringify(session)}`);
    }
    switch (method) {
      case "session.new":
        this.#session++;
        // One session at a time: a new session starts with no history.
        this.#actions.length = 0;
        return { session: `sim-session-${this.#session}`, run: `sim-run-${this.#session}` };
      case "session.end":
        this.#ended.add(session as string);
        return {};
      case "app.open":
        return this.#open((params as Methods["app.open"]["params"]).url);
      case "act.perform":
        return this.#act(params as Methods["act.perform"]["params"]);
      case "assert.state":
        return this.#assertState(params as Methods["assert.state"]["params"]);
      case "assert.history":
        return this.#assertHistory(params as Methods["assert.history"]["params"]);
      default:
        return fail("not_implemented", `${method} is not simulated`);
    }
  }

  #open(url: string): Methods["app.open"]["result"] {
    this.#state = { ...initial(), runs: this.#runs() };
    const { run, event } = parseHash(new URL(url).hash);
    if (run) this.#load(run);
    if (event !== undefined) this.#state = update(this.#state, { type: "event", seq: event });
    this.#version++;
    return { version: this.#version };
  }

  #act(params: Methods["act.perform"]["params"]): Methods["act.perform"]["result"] {
    if (params.intent !== "tap") fail("not_implemented", `${params.intent} is not simulated; the live view only needs tap`);
    const node = this.#one(params.locator);
    const msg = node.el?.onClick;
    if (!msg) fail("not_actionable", `${describe(params.locator)} has no tap action`);
    this.#actions.push(params.locator);
    if (msg.type === "run") this.#load(msg.id);
    else this.#state = update(this.#state, msg);
    const from = this.#version++;
    return { outcome: "pass", received_by: "sim", diff: { from_version: from, to_version: this.#version, ops: [] } };
  }

  #assertState({ locator, expect }: Methods["assert.state"]["params"]): AssertResult {
    const found = find(this.#tree(), locator);
    if (expect.visible === false) {
      return found.length === 0
        ? { outcome: "pass", detail: `no ${describe(locator)}` }
        : { outcome: "fail", detail: `${describe(locator)} is visible` };
    }
    if (found.length === 0) return { outcome: "fail", detail: `no ${describe(locator)}` };
    const node = this.#one(locator);
    const problems: string[] = [];
    if (expect.enabled !== undefined && expect.enabled === node.states.includes("disabled")) {
      problems.push(expect.enabled ? "is disabled" : "is enabled");
    }
    if (expect.name !== undefined && node.name !== expect.name) problems.push(`is named ${JSON.stringify(node.name)}`);
    if (expect.value !== undefined) problems.push("has no value in the live view");
    return problems.length === 0
      ? { outcome: "pass", detail: `${describe(locator)} as expected` }
      : { outcome: "fail", detail: `${describe(locator)} ${problems.join(", ")}` };
  }

  #indexes(matcher: EventMatcher): number[] {
    if (matcher.stream !== "action" || !matcher.locator) return [];
    return this.#actions.flatMap((l, i) => (same(l, matcher.locator) ? [i] : []));
  }

  #assertHistory({ predicate, subject, other }: Methods["assert.history"]["params"]): AssertResult {
    const hits = this.#indexes(subject);
    if (predicate === "once") {
      return hits.length === 1
        ? { outcome: "pass", detail: "happened once", events: hits }
        : { outcome: "fail", detail: `happened ${hits.length} times`, events: hits };
    }
    if (predicate === "never") {
      return hits.length === 0 ? { outcome: "pass", detail: "never happened" } : { outcome: "fail", detail: `happened ${hits.length} times`, events: hits };
    }
    if (!other) fail("invalid_params", "before needs other");
    const later = this.#indexes(other);
    const ok = hits.length > 0 && later.length > 0 && hits[0]! < later[0]!;
    return { outcome: ok ? "pass" : "fail", detail: ok ? "happened before" : "did not happen before", events: [...hits, ...later] };
  }
}
