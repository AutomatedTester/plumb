// Setup functions for the snapshots the checkout's tests start from
// (`[world.snapshots]` in the root plumb.toml). Each builds its state
// through the web client, as a person would.
import type { Checkout } from "../harness/checkout.ts";

/** A cart holding beans, a mug and filters, remembered by the browser. */
export async function cartWith3Items(checkout: Checkout, base: string): Promise<void> {
  await checkout.session.open(base);
  await checkout.add("House blend beans, 250 g").tap();
  await checkout.add("Enamel mug").tap();
  await checkout.add("Paper filters, pack of 100").tap();
}
