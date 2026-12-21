// How Plumb mounts a live view component alone (spec/components.md): a
// component is a function from props to VNodes, rendered into the root.
import { mount as render } from "../src/dom.ts";
import type { VNode } from "../src/vnode.ts";

export function mount(root: HTMLElement, component: unknown, props: Record<string, unknown>): void {
  // The view is read-only on its own: a mounted component has nothing to
  // dispatch its clicks to.
  render(root, (component as (props: Record<string, unknown>) => VNode)(props), () => {});
}

export function unmount(root: HTMLElement): void {
  root.replaceChildren();
}
