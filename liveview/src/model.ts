// Timeline data as the live view reads it, and the pure functions that turn
// a run's events into what the view shows: the tree at an event, the frame
// at an event and a one-line summary of each event. Types mirror
// spec/timeline.schema.json and the protocol's Node and TreeDiff.
import type { Stream } from "./vnode.ts";

export type { Stream } from "./vnode.ts";

export const STREAMS: readonly Stream[] = ["action", "tree", "network", "log", "clock", "frame"];

export interface Run {
  id: string;
  started_at: string;
  outcome: "pass" | "fail" | "tool_error" | "running";
  nondeterminism: string[];
  dep_hash?: string;
}

export interface TimelineEvent {
  seq: number;
  t: number;
  stream: Stream;
  run: string;
  cause?: string;
  body: Record<string, unknown>;
}

/** A frame near a divergence (protocol FrameRef). */
export interface FrameRef {
  run: string;
  seq: number;
  blob: string;
}

/** The reply of timeline.diverge (protocol DivergeResult), as the live view
 * reads it from <run>/diverge.json. */
export interface DivergeResult {
  run: string;
  baseline: string;
  outcome: "same" | "diverged";
  aligned: number;
  same_inputs: boolean;
  first?: {
    kind: "changed" | "missing" | "extra";
    line: string;
    event?: TimelineEvent;
    counterpart?: TimelineEvent;
    frames: { before?: FrameRef; after?: FrameRef; baseline_before?: FrameRef; baseline_after?: FrameRef };
  };
  nondeterminism?: { escaped?: string };
  bytes: number;
}

export interface SemanticNode {
  id: string;
  role: string;
  name: string;
  value?: string;
  states: string[];
  actions: string[];
  bounds: { x: number; y: number; width: number; height: number };
  owner?: string;
  children: SemanticNode[];
}

export type TreeOp =
  | { op: "add"; parent: string; index: number; node: SemanticNode }
  | { op: "remove"; id: string }
  /** The root itself was replaced, as by a navigation; the only op in its diff. */
  | { op: "root"; node: SemanticNode }
  | { op: "change"; id: string; fields: Partial<Omit<SemanticNode, "id" | "children" | "owner">> };

export interface TreeDiff {
  from_version: number;
  to_version: number;
  ops: TreeOp[];
}

export interface Tree {
  version: number;
  root: SemanticNode;
}

export function parseEvents(text: string): TimelineEvent[] {
  return text
    .split("\n")
    .filter((line) => line.trim() !== "")
    .map((line) => JSON.parse(line) as TimelineEvent);
}

function findNode(node: SemanticNode, id: string): SemanticNode | undefined {
  if (node.id === id) return node;
  for (const child of node.children) {
    const found = findNode(child, id);
    if (found) return found;
  }
  return undefined;
}

function findParent(node: SemanticNode, id: string): SemanticNode | undefined {
  for (const child of node.children) {
    if (child.id === id) return node;
    const found = findParent(child, id);
    if (found) return found;
  }
  return undefined;
}

/** Applies a diff to a tree, returning a new tree. The input is not changed. */
export function applyDiff(tree: Tree, diff: TreeDiff): Tree {
  if (diff.from_version !== tree.version) {
    throw new Error(`tree is at version ${tree.version}, diff is from version ${diff.from_version}`);
  }
  let root = structuredClone(tree.root);
  for (const op of diff.ops) {
    if (op.op === "root") {
      // A new page: its probe numbers versions afresh, so to_version may be
      // lower than from_version.
      root = structuredClone(op.node);
    } else if (op.op === "add") {
      const parent = findNode(root, op.parent);
      if (!parent) throw new Error(`add: no parent node ${op.parent}`);
      parent.children.splice(op.index, 0, structuredClone(op.node));
    } else if (op.op === "remove") {
      const parent = findParent(root, op.id);
      if (!parent) throw new Error(`remove: no node ${op.id}`);
      parent.children = parent.children.filter((c) => c.id !== op.id);
    } else {
      const node = findNode(root, op.id);
      if (!node) throw new Error(`change: no node ${op.id}`);
      Object.assign(node, op.fields);
    }
  }
  return { version: diff.to_version, root };
}

/** The semantic tree as it stood after the given event, or undefined if no
 * tree had been recorded yet. */
export function treeAt(events: readonly TimelineEvent[], seq: number): Tree | undefined {
  let tree: Tree | undefined;
  for (const event of events) {
    if (event.seq > seq) break;
    if (event.stream !== "tree") continue;
    if ("root" in event.body) {
      tree = { version: event.body["version"] as number, root: structuredClone(event.body["root"] as SemanticNode) };
    } else if (tree && "diff" in event.body) {
      // A tree body stored as a blob reference cannot be replayed here; it is
      // skipped, and the next snapshot brings the tree back.
      tree = applyDiff(tree, event.body["diff"] as TreeDiff);
    }
  }
  return tree;
}

/** The latest frame recorded at or before the given event. */
export function frameAt(events: readonly TimelineEvent[], seq: number): TimelineEvent | undefined {
  let frame: TimelineEvent | undefined;
  for (const event of events) {
    if (event.seq > seq) break;
    if (event.stream === "frame") frame = event;
  }
  return frame;
}

interface LocatorLike {
  role?: string;
  name?: string;
  handle?: string;
  within?: LocatorLike;
}

export function describeLocator(locator: LocatorLike): string {
  const self = locator.handle !== undefined ? `handle "${locator.handle}"` : `${locator.role}${locator.name === undefined ? "" : ` "${locator.name}"`}`;
  return locator.within ? `${self} in ${describeLocator(locator.within)}` : self;
}

function describeExpect(expect: Record<string, unknown>): string {
  return Object.entries(expect)
    .map(([key, value]) =>
      key === "visible" ? (value ? "visible" : "hidden") : key === "enabled" ? (value ? "enabled" : "disabled") : `${key} ${JSON.stringify(value)}`,
    )
    .join(", ");
}

/** The snapshot a run's browser state was restored from before the app
 * opened: Plumb's snapshot.restored record (timeline SnapshotRestoredBody). */
export interface StartingSnapshot {
  /** The record's seq. */
  seq: number;
  name: string;
  id: string;
  /** The blob holding the snapshot's browser state. */
  state: string;
  bytes: number;
}

const isRestore = (e: TimelineEvent): boolean => e.stream === "action" && e.body["source"] === "plumb" && e.body["event"] === "snapshot.restored";

/** The snapshot the run started from, if it was restored before any of the
 * test's own actions. */
export function startingSnapshot(events: readonly TimelineEvent[]): StartingSnapshot | undefined {
  for (const event of events) {
    if (isRestore(event)) {
      const b = event.body;
      return { seq: event.seq, name: String(b["name"]), id: String(b["id"]), state: String(b["state"]), bytes: Number(b["bytes"]) };
    }
    // The test's first action means the app has opened without one.
    if (event.stream === "action" && event.body["source"] !== "plumb") return undefined;
  }
  return undefined;
}

function summarizeAction(body: Record<string, unknown>): string {
  if (body["source"] === "plumb") {
    return body["event"] === "snapshot.restored"
      ? `restored snapshot ${String(body["name"])} (${String(body["bytes"])} bytes)`
      : `plumb: ${String(body["event"])}`;
  }
  const intent = String(body["intent"]);
  const locator = body["locator"] ? describeLocator(body["locator"] as LocatorLike) : "";
  let what: string;
  if (intent === "open") what = `open ${String(body["url"])}`;
  else if (intent === "type") what = `type ${JSON.stringify(body["text"])} into ${locator}`;
  else if (intent === "choose") what = `choose ${JSON.stringify(body["text"])} in ${locator}`;
  else if (intent === "assert") what = `assert ${locator} ${describeExpect((body["expect"] as Record<string, unknown>) ?? {})}`;
  else what = `${intent} ${locator}`;
  const outcome = body["outcome"] === undefined ? "" : `: ${String(body["outcome"])}`;
  const detail = body["detail"] === undefined ? "" : `: ${String(body["detail"])}`;
  return `${what}${outcome}${detail}`;
}

function countOps(diff: TreeDiff): string {
  const counts = new Map<string, number>();
  for (const op of diff.ops) counts.set(op.op, (counts.get(op.op) ?? 0) + 1);
  return [...counts].map(([op, n]) => `${n} ${op}`).join(", ") || "no changes";
}

/** One line describing an event, for the event list. */
export function summary(event: TimelineEvent): string {
  const b = event.body;
  if (typeof b["blob"] === "string") {
    return `${event.stream === "frame" ? "frame" : "stored body"} ${String(b["media_type"] ?? "")}`.trim();
  }
  switch (event.stream) {
    case "action":
      return summarizeAction(b);
    case "network":
      return summarizeNetwork(b);
    case "log":
      return `${String(b["level"])} from ${String(b["source"])}: ${String(b["text"])}`;
    case "tree":
      if ("root" in b) return `snapshot, version ${String(b["version"])}`;
      return `diff to version ${(b["diff"] as TreeDiff).to_version}: ${countOps(b["diff"] as TreeDiff)}`;
    case "frame":
      return `frame ${String(b["media_type"] ?? "")}`.trim();
    case "clock":
      return summarizeClock(b);
  }
}

function summarizeNetwork(b: Record<string, unknown>): string {
  const what = `${String(b["method"])} ${String(b["url"])}`;
  switch (b["phase"]) {
    case "request":
      return `${what} sent`;
    case "error":
      return `${what} failed: ${String(b["error"])}`;
    case "refused":
      return `${what} refused: no fixture, tape or pass-through answers it`;
    default: {
      const by = b["answered_by"] as AnsweredBy | undefined;
      return `${what} ${String(b["status"])} (${String(b["duration_ms"])} ms)${by ? ` from ${describeAnswer(by)}` : ""}`;
    }
  }
}

/** What answered a request in a gated world (timeline AnsweredBy). */
export type AnsweredBy =
  | { kind: "fixture"; name: string }
  | { kind: "tape"; tape: string; entry: number }
  | { kind: "pass_through"; host: string };

export function describeAnswer(by: AnsweredBy): string {
  switch (by.kind) {
    case "fixture":
      return `fixture ${by.name}`;
    case "tape":
      return `tape ${by.tape}, entry ${by.entry}`;
    case "pass_through":
      return `pass-through ${by.host}`;
  }
}

/** One request as it stood at an event: its latest step at or before it. */
export interface Exchange {
  /** The request's id on the network stream. */
  request: string;
  /** The seq of the request's first step, which names it in the log. */
  seq: number;
  method: string;
  url: string;
  phase: "request" | "response" | "error" | "refused";
  status?: number;
  duration_ms?: number;
  error?: string;
  answeredBy?: AnsweredBy;
  periodic: boolean;
}

/** The requests seen up to and including the given event, in the order they
 * were first seen, each at its latest step by then. */
export function exchangesAt(events: readonly TimelineEvent[], seq: number): Exchange[] {
  const byId = new Map<string, Exchange>();
  for (const event of events) {
    if (event.seq > seq) break;
    if (event.stream !== "network") continue;
    const b = event.body;
    const id = String(b["request"]);
    const step: Exchange = {
      request: id,
      seq: byId.get(id)?.seq ?? event.seq,
      method: String(b["method"]),
      url: String(b["url"]),
      phase: (b["phase"] as Exchange["phase"] | undefined) ?? "response",
      periodic: b["periodic"] === true || byId.get(id)?.periodic === true,
    };
    if (typeof b["status"] === "number") step.status = b["status"];
    if (typeof b["duration_ms"] === "number") step.duration_ms = b["duration_ms"];
    if (typeof b["error"] === "string") step.error = b["error"];
    if (b["answered_by"] !== undefined) step.answeredBy = b["answered_by"] as AnsweredBy;
    // Map.set on an existing key keeps its first-seen position.
    byId.set(id, step);
  }
  return [...byId.values()];
}

export interface Escape {
  seq: number;
  api: string;
  detail?: string;
}

/** The run clock as it stood at an event. */
export interface ClockAt {
  mode: "virtual" | "real";
  /** The wall time the clock started at. */
  start: string;
  seed?: number;
  /** Virtual runs: nanoseconds on the run clock, as of the last advance. */
  position?: number;
  /** Virtual runs: the wall time the app saw at that position. */
  wall?: string;
  /** Timers and time sources that escaped the clock by then. */
  escaped: Escape[];
}

/** The clock at the given event, or undefined before the run's clock starts. */
export function clockAt(events: readonly TimelineEvent[], seq: number): ClockAt | undefined {
  let clock: ClockAt | undefined;
  for (const event of events) {
    if (event.seq > seq) break;
    if (event.stream !== "clock") continue;
    const b = event.body;
    if (b["kind"] === "start") {
      clock = { mode: b["mode"] === "virtual" ? "virtual" : "real", start: String(b["wall"]), escaped: [] };
      if (typeof b["seed"] === "number") clock.seed = b["seed"];
    } else if (clock && b["kind"] === "advance") {
      clock.position = Number(b["to"]);
    } else if (clock && b["kind"] === "escaped") {
      const escape: Escape = { seq: event.seq, api: String(b["api"]) };
      if (typeof b["detail"] === "string") escape.detail = b["detail"];
      clock.escaped.push(escape);
    }
  }
  if (clock?.mode === "virtual") {
    // The virtual clock moves only on advance, so it starts at 0.
    clock.position ??= 0;
    clock.wall = new Date(Date.parse(clock.start) + clock.position / 1_000_000).toISOString();
  }
  return clock;
}

function summarizeClock(b: Record<string, unknown>): string {
  switch (b["kind"]) {
    case "start":
      return b["mode"] === "real"
        ? "wall-clock"
        : `virtual clock from ${String(b["wall"])}${b["seed"] === undefined ? "" : `, seed ${String(b["seed"])}`}`;
    case "advance":
      return `advance ${(Number(b["to"]) - Number(b["from"])) / 1_000_000} ms, ${String(b["fired"])} timers fired`;
    case "escaped":
      return `escaped the clock: ${String(b["api"])}`;
    default:
      return "clock";
  }
}

/** Run-clock nanoseconds as milliseconds since the run started. */
export function formatTime(t: number): string {
  return `${(t / 1_000_000).toFixed(1)} ms`;
}
