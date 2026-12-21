// A run's outcome, as a status named by it: the live view shows it at the
// top of each run, and its component tests mount it alone.
import type { Run } from "./model.ts";
import { h, type VNode } from "./vnode.ts";

export interface OutcomeBadgeProps {
  outcome: Run["outcome"];
}

export function OutcomeBadge({ outcome }: OutcomeBadgeProps): VNode {
  return h("p", { role: "status", "aria-label": `Outcome: ${outcome}`, class: `outcome ${outcome}` }, `Outcome: ${outcome}`);
}
