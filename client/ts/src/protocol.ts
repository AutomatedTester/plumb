// Plumb protocol types, mirroring spec/protocol.schema.json.
// The schema is the source of truth; test/spec.test.ts keeps the two in step.

export const METHODS = [
  "session.new",
  "session.end",
  "app.open",
  "act.perform",
  "tree.get",
  "assert.state",
  "assert.history",
  "timeline.query",
  "build.run",
  "test.run",
] as const;

export type Method = (typeof METHODS)[number];

export type Outcome = "pass" | "fail" | "tool_error";

export type ErrorKind =
  | "parse_error"
  | "invalid_request"
  | "method_not_found"
  | "invalid_params"
  | "not_found"
  | "ambiguous"
  | "not_actionable"
  | "not_idle"
  | "not_implemented"
  | "tool_error";

export interface Bounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** Find an element by meaning: a role and name, or a declared test handle. */
export type Locator =
  | { role: string; name?: string; within?: Locator }
  | { handle: string; within?: Locator };

export interface Node {
  id: string;
  role: string;
  name: string;
  value?: string;
  states: string[];
  actions: string[];
  bounds: Bounds;
  owner?: string;
  children: Node[];
}

export type TreeOp =
  | { op: "add"; parent: string; index: number; node: Node }
  | { op: "remove"; id: string }
  /** The root itself was replaced, as by a navigation; the only op in its diff. */
  | { op: "root"; node: Node }
  | { op: "change"; id: string; fields: Partial<Omit<Node, "id" | "children" | "owner">> };

export interface TreeDiff {
  from_version: number;
  to_version: number;
  ops: TreeOp[];
}

/** The BiDi channel the in-page probe sends ProbeMessages on. See spec/probe.md. */
export const PROBE_CHANNEL = "plumb.probe";

/** The property of globalThis that holds the probe hook. */
export const PROBE_GLOBAL = "__plumbProbe";

/** Busy reasons with a fixed meaning: a fresh page before its load event, and unhandled input. */
export const BUSY_REASONS = ["load", "input"] as const;

export type ProbeBusyReason = (typeof BUSY_REASONS)[number];

/** Sent by the in-page probe to the daemon on PROBE_CHANNEL. */
export type ProbeMessage =
  | { type: "tree.diff"; diff: TreeDiff }
  | { type: "idle"; version: number }
  | { type: "busy"; reasons: string[] }
  | { type: "version"; version: number }
  | { type: "log"; level: "debug" | "info" | "warn" | "error"; text: string };

/** Sent by the daemon to the in-page probe through globalThis.__plumbProbe.call. */
export type ProbeCommand =
  | { type: "snapshot" }
  | { type: "hitTest"; x: number; y: number }
  | { type: "register"; work: string; periodic: boolean };

/** The reply to a snapshot command. */
export interface ProbeSnapshot {
  version: number;
  root: Node;
}

/** The reply to a hitTest command: the node id at the point, or null. */
export type ProbeHitTest = string | null;

/** The reply each command type gets. */
export interface ProbeReplies {
  snapshot: ProbeSnapshot;
  hitTest: ProbeHitTest;
  register: null;
}

/** globalThis.__plumbProbe: shared by every probe in a page. */
export interface ProbeHook {
  /** By command type. A handler answers with ProbeReplies[type], or a promise of it. */
  handlers: {
    [T in ProbeCommand["type"]]?: (
      command: Extract<ProbeCommand, { type: T }>,
    ) => ProbeReplies[T] | Promise<ProbeReplies[T]>;
  };
  /** Runs the handler for command.type, and throws when there is none. */
  call(command: ProbeCommand): unknown;
  /** The latest tree version, while the tree probe is installed. */
  version?: number;
}

export type Stream = "action" | "tree" | "network" | "log" | "clock" | "frame";

export interface Event {
  seq: number;
  t: number;
  stream: Stream;
  run: string;
  cause?: string;
  body: Record<string, unknown>;
}

/** What answered a request in a gated world. */
export type AnsweredBy =
  | { kind: "fixture"; name: string }
  | { kind: "tape"; tape: string; entry: number }
  | { kind: "pass_through"; host: string };

/** The body of an event on the network stream: one step of one request. */
export interface NetworkBody {
  phase: "request" | "response" | "error" | "refused";
  /** The request's id, the same on each of its steps. */
  request: string;
  method: string;
  url: string;
  redirect_count?: number;
  /** Required for a response. */
  status?: number;
  mime_type?: string;
  from_cache?: boolean;
  /** Required for an error. */
  error?: string;
  duration_ms?: number;
  /** Never on a refused request. */
  answered_by?: AnsweredBy;
  periodic?: boolean;
  request_body?: string;
  response_body?: string;
}

/** The body of an event on the clock stream. from and to are nanoseconds on the run clock. */
export type ClockBody =
  | { kind: "start"; mode: "virtual" | "real"; wall: string; seed: number }
  | { kind: "advance"; from: number; to: number; reason: "duration" | "next_timer"; fired: number }
  | { kind: "escaped"; api: string; detail?: string };

export interface EventMatcher {
  stream: Stream;
  locator?: Locator;
  method?: string;
  url?: string;
}

export interface Candidate {
  node: string;
  locator: Locator;
}

export interface NextCall {
  method: Method;
  params?: Record<string, unknown>;
}

export interface ProtocolError {
  code: number;
  message: string;
  data: { kind: ErrorKind; candidates: Candidate[]; next: NextCall[] };
}

export interface RunResult {
  outcome: Outcome;
  run: string;
  items: { name: string; outcome: Outcome | "skipped"; reason?: string }[];
}

export interface AssertResult {
  outcome: Outcome;
  detail: string;
  events?: number[];
}

/** Params and result for each method. */
export interface Methods {
  "session.new": { params: { capabilities?: string[] }; result: { session: string; run?: string } };
  "session.end": { params: { session: string }; result: Record<string, never> };
  "app.open": { params: { session: string; url: string }; result: { version: number } };
  "act.perform": {
    params: {
      session: string;
      intent: "tap" | "type" | "choose" | "scroll" | "hover";
      locator: Locator;
      text?: string;
    };
    result: { outcome: Outcome; received_by: string; diff: TreeDiff };
  };
  "tree.get": {
    params: { session: string; handle?: string; depth?: number; max_bytes?: number };
    result: { version: number; root: Node; bytes: number; handles: string[] };
  };
  "assert.state": {
    params: {
      session: string;
      locator: Locator;
      expect: { visible?: boolean; enabled?: boolean; value?: string; name?: string };
    };
    result: AssertResult;
  };
  "assert.history": {
    params: {
      session: string;
      predicate: "once" | "never" | "before";
      subject: EventMatcher;
      other?: EventMatcher;
    };
    result: AssertResult;
  };
  "timeline.query": {
    params: { run: string; streams?: Stream[]; from_seq?: number; to_seq?: number; max_bytes?: number };
    result: { events: Event[]; bytes: number; next_seq?: number };
  };
  "build.run": { params: { targets?: string[] }; result: RunResult };
  "test.run": { params: { selection: "all" | "affected"; filter?: string }; result: RunResult };
}

export interface Request<M extends Method = Method> {
  jsonrpc: "2.0";
  id: number;
  method: M;
  params: Methods[M]["params"];
}

export type Response =
  | { jsonrpc: "2.0"; id: number; result: unknown }
  | { jsonrpc: "2.0"; id: number | null; error: ProtocolError };

export function request<M extends Method>(id: number, method: M, params: Methods[M]["params"]): Request<M> {
  return { jsonrpc: "2.0", id, method, params };
}
