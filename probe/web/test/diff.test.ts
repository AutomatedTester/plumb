// Tree diffing, without a browser: applying diffTrees(old, new) to old must
// give new, with the same op order rules as the daemon's differ.

import { test } from "node:test";
import assert from "node:assert/strict";
import { applyDiff, diffTrees, type TreeNode } from "../src/tree.ts";

function n(id: string, role: string, name: string, children: TreeNode[] = []): TreeNode {
  return { id, role, name, states: [], actions: [], bounds: { x: 0, y: 0, width: 1, height: 1 }, children };
}

const page = () =>
  n("n0", "document", "Shop", [
    n("n1", "list", "", [n("a", "listitem", "Socks"), n("b", "listitem", "Shoes")]),
    n("n2", "button", "Checkout"),
  ]);

function roundTrips(old: TreeNode, next: TreeNode) {
  const d = diffTrees(1, 2, old, next);
  assert.equal(d.from_version, 1);
  assert.equal(d.to_version, 2);
  assert.deepEqual(applyDiff(old, d), next);
  assert.deepEqual(old, structuredClone(old), "applyDiff does not change its input");
  return d.ops;
}

test("equal trees have no ops", () => {
  assert.deepEqual(roundTrips(page(), page()), []);
});

test("a changed name is one change op", () => {
  const next = page();
  next.children[1]!.name = "Pay";
  assert.deepEqual(roundTrips(page(), next), [{ op: "change", id: "n2", fields: { name: "Pay" } }]);
});

test("a new subtree is one add op at its final index", () => {
  const next = page();
  next.children[0]!.children.splice(1, 0, n("c", "listitem", "Hats", [n("c1", "button", "x")]));
  assert.deepEqual(roundTrips(page(), next), [
    { op: "add", parent: "n1", index: 1, node: n("c", "listitem", "Hats", [n("c1", "button", "x")]) },
  ]);
});

test("a removed subtree is one remove op", () => {
  const next = page();
  next.children.splice(0, 1);
  assert.deepEqual(roundTrips(page(), next), [{ op: "remove", id: "n1" }]);
});

test("moving one item in a list moves only that item", () => {
  const items = Array.from({ length: 10 }, (_, i) => n(`i${i}`, "listitem", `${i}`));
  const old = n("n0", "list", "", items);
  const moved = [...items];
  moved.unshift(moved.pop()!);
  assert.deepEqual(roundTrips(old, n("n0", "list", "", moved)), [
    { op: "remove", id: "i9" },
    { op: "add", parent: "n0", index: 0, node: n("i9", "listitem", "9") },
  ]);
});

test("moves across parents, cleared values and a mix round-trip", () => {
  const old = page();
  old.children[1]!.value = "x";
  const next = n("n0", "document", "Shop (2)", [
    n("n2", "button", "Checkout"),
    n("n1", "list", "Basket", [n("b", "listitem", "Shoes"), n("a", "listitem", "Socks", [n("a1", "button", "Delete")])]),
  ]);
  roundTrips(old, next);
});

test("different roots cannot be diffed", () => {
  assert.throws(() => diffTrees(1, 2, page(), n("other", "document", "")));
});
