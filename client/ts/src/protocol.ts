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

export type Stream = "action" | "tree" | "network" | "log" | "clock" | "frame";

export interface Event {
  seq: number;
  t: number;
  stream: Stream;
  run: string;
  cause?: string;
  body: Record<string, unknown>;
}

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
