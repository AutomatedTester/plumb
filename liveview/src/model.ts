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

function summarizeAction(body: Record<string, unknown>): string {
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
      return `${String(b["method"])} ${String(b["url"])} ${String(b["status"])} (${String(b["duration_ms"])} ms)`;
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
