// @live spul-daemon: a real Spul daemon runs the shop and drives it in a browser.
// A pricing bug on a server, seen in the browser: Spul says which query is
// behind the wrong total. The bug is each stack's own (../README.md).
import assert from "node:assert/strict";
import { expect } from "../../../client/ts/src/index.ts";
import type { Bug } from "./bug.ts";
import { opener, test, type Stack } from "./harness.ts";
import type { Shop } from "./shop.ts";

/** Registers the test. With `bug`, BULK takes 5% off a basket of £119.85
 * where it should take 10%. `query` is the one that `bug` changes the
 * answer of. */
export function pricingBug(stack: Stack, bug: Bug, query: RegExp): void {
  const open = opener(stack);

  test("a wrong discount is traced to the query behind it", async () => {
    const discounted = async (shop: Shop) => {
      await shop.buy("Hand grinder", 3);
      await shop.menu("Basket").tap();
      await shop.code().type("BULK");
      await shop.applyCode().tap();
    };
    const good = await open();
    await discounted(good);
    await expect(good.total("Total £129.43")).toBeVisible();
    const baseline = await open.finish();

    const bad = await open.withBug(bug);
    await discounted(bad);
    await expect(bad.total("Total £136.63")).toBeVisible();
    const run = await open.finish();

    const { outcome, first } = await open.compare(run, baseline);
    assert.equal(outcome, "diverged");
    // What a person sees first is wrong because of the request, and that
    // because of the query.
    assert.equal(first!.process, "browser", first!.line);
    assert.match(first!.line, query);
  });
}
