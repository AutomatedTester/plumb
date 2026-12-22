// Turns VNodes into real DOM. The whole view is re-rendered on each change;
// the focused control is found again by its data-key so keyboard users keep
// their place, and a box that scrolls sideways shows the chosen item in it.
import type { Msg, VNode } from "./vnode.ts";

function build(node: VNode, dispatch: (msg: Msg) => void): HTMLElement {
  const el = document.createElement(node.tag);
  for (const [name, value] of Object.entries(node.attrs)) {
    if (value === undefined || value === false) continue;
    if (name === "checked" && el instanceof HTMLInputElement) el.checked = true;
    el.setAttribute(name, value === true ? "" : String(value));
  }
  const msg = node.onClick;
  if (msg) el.addEventListener(el instanceof HTMLInputElement ? "change" : "click", () => dispatch(msg));
  for (const child of node.children) {
    el.append(typeof child === "string" ? document.createTextNode(child) : build(child, dispatch));
  }
  return el;
}

export function mount(root: HTMLElement, node: VNode, dispatch: (msg: Msg) => void): void {
  const focused = document.activeElement?.getAttribute("data-key");
  root.replaceChildren(build(node, dispatch));
  if (focused) root.querySelector<HTMLElement>(`[data-key="${CSS.escape(focused)}"]`)?.focus();
  // The new boxes start at their left edge.
  for (const box of root.querySelectorAll<HTMLElement>(".lane-scroll")) {
    const chosen = box.querySelector<HTMLElement>('[aria-current="true"]');
    if (chosen) box.scrollLeft = chosen.getBoundingClientRect().left - box.getBoundingClientRect().left - box.clientWidth / 2;
  }
}
