// The semantic tree builder (workstream W4). Runs in the page; must stay a
// single module with no imports so it can be injected as one script.

export interface Bounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** One node of the semantic tree; mirrors Node in spec/protocol.schema.json. */
export interface TreeNode {
  id: string;
  role: string;
  name: string;
  value?: string;
  states: string[];
  actions: string[];
  bounds: Bounds;
  owner?: string;
  children: TreeNode[];
}

export interface NodeFields {
  role?: string;
  name?: string;
  value?: string;
  states?: string[];
  actions?: string[];
  bounds?: Bounds;
}

export type TreeOp =
  | { op: "add"; parent: string; index: number; node: TreeNode }
  | { op: "remove"; id: string }
  | { op: "change"; id: string; fields: NodeFields };

export interface TreeDiff {
  from_version: number;
  to_version: number;
  ops: TreeOp[];
}

export type ProbeMessage = { type: "tree.diff"; diff: TreeDiff };

export interface TreeProbe {
  snapshot(): { version: number; root: TreeNode };
  hitTest(x: number, y: number): string | null;
  stop(): void;
}

export function createTreeProbe(_doc: Document, _send: (m: ProbeMessage) => void): TreeProbe {
  throw new Error("not implemented");
}

export function diffTrees(_from: number, _to: number, _old: TreeNode, _next: TreeNode): TreeDiff {
  throw new Error("not implemented");
}

export function applyDiff(_root: TreeNode, _diff: TreeDiff): TreeNode {
  throw new Error("not implemented");
}
