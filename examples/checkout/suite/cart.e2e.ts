// @live plumb-daemon: a real Plumb daemon drives the web client in a browser, with the services answered from tapes.
// Filling the cart and pricing it.
import { expect } from "../../../client/ts/src/index.ts";
import { checkoutSuite, test } from "../harness/harness.ts";

const open = checkoutSuite();

test("client: the catalogue lists every product with its price", async () => {
  const checkout = await open();
  await expect(checkout.title()).toBeVisible();
  await expect(checkout.add("House blend beans, 250 g")).toBeVisible();
  await expect(checkout.add("Enamel mug")).toBeVisible();
  await expect(checkout.add("Paper filters, pack of 100")).toBeVisible();
  await expect(checkout.add("Hand grinder")).toBeVisible();
  await expect(checkout.empty()).toBeVisible();
});

test("client: adding products fills the cart and prices it with VAT", async () => {
  const checkout = await open();
  await checkout.add("Enamel mug").tap();
  await checkout.add("Enamel mug").tap();
  await checkout.add("House blend beans, 250 g").tap();
  await expect(checkout.line("2 × Enamel mug, £24.00")).toBeVisible();
  await expect(checkout.line("1 × House blend beans, 250 g, £8.50")).toBeVisible();
  await expect(checkout.total("Subtotal £32.50")).toBeVisible();
  await expect(checkout.total("VAT £6.50")).toBeVisible();
  await expect(checkout.total("Total £39.00")).toBeVisible();
});

test("client: removing the last of a product takes its line away", async () => {
  const checkout = await open();
  await checkout.add("Hand grinder").tap();
  await expect(checkout.line("1 × Hand grinder, £39.95")).toBeVisible();
  await checkout.removeOne("Hand grinder").tap();
  await expect(checkout.line("1 × Hand grinder, £39.95")).toBeHidden();
  await expect(checkout.empty()).toBeVisible();
});

test("a cart with three items opens as it was left", async () => {
  const checkout = await open();
  await expect(checkout.line("1 × House blend beans, 250 g, £8.50")).toBeVisible();
  await expect(checkout.line("1 × Enamel mug, £12.00")).toBeVisible();
  await expect(checkout.line("1 × Paper filters, pack of 100, £4.50")).toBeVisible();
  await expect(checkout.total("Total £30.00")).toBeVisible();
});
