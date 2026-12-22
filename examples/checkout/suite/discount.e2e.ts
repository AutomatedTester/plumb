// @live plumb-daemon: a real Plumb daemon drives the web client in a browser, with the services answered from tapes.
// Discount codes.
import { expect } from "../../../client/ts/src/index.ts";
import { checkoutSuite, test } from "../harness/harness.ts";

const open = checkoutSuite();

test("client: a discount code takes its percentage off before VAT", async () => {
  const checkout = await open();
  await checkout.add("Enamel mug").tap();
  await checkout.add("Enamel mug").tap();
  await checkout.code().type("welcome10");
  await checkout.applyCode().tap();
  await expect(checkout.note("WELCOME10 applied.")).toBeVisible();
  await expect(checkout.total("Discount WELCOME10 (10%) −£2.40")).toBeVisible();
  await expect(checkout.total("VAT £4.32")).toBeVisible();
  await expect(checkout.total("Total £25.92")).toBeVisible();
});

test("client: a code the shop does not know is refused by name", async () => {
  const checkout = await open();
  await checkout.add("Enamel mug").tap();
  await checkout.code().type("SAVE99");
  await checkout.applyCode().tap();
  await expect(checkout.problem("SAVE99 is not a discount code.")).toBeVisible();
  await expect(checkout.total("Total £14.40")).toBeVisible();
});

test("client: a code below its lowest tier says how much more to spend", async () => {
  const checkout = await open();
  await checkout.add("Hand grinder").tap();
  await checkout.code().type("BULK");
  await checkout.applyCode().tap();
  await expect(checkout.problem("BULK needs a subtotal of £50.00 or more.")).toBeVisible();
});
