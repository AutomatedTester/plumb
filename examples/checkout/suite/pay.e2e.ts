// @live plumb-daemon: a real Plumb daemon drives the web client in a browser, with the services answered from tapes.
// Paying with a saved card.
import { expect } from "../../../client/ts/src/index.ts";
import { checkoutSuite, test } from "../harness/harness.ts";

const open = checkoutSuite();

test("client: paying with a saved card confirms the order and promises a receipt", async () => {
  const checkout = await open();
  await checkout.add("House blend beans, 250 g").tap();
  await expect(checkout.pay("£10.20")).toBeDisabled();
  await checkout.card("Visa ending 4242, expires 12/2030").tap();
  await checkout.pay("£10.20").tap();
  await expect(checkout.confirmed(1001)).toBeVisible();
  await expect(checkout.note("You paid £10.20 with your Visa ending 4242.")).toBeVisible();
  await expect(checkout.note("A receipt is on its way to sam@example.com.")).toBeVisible();
});

test("client: an expired card is declined and another can be chosen", async () => {
  const checkout = await open();
  await checkout.add("Enamel mug").tap();
  await checkout.card("Visa ending 0005, expired 11/2025").tap();
  await checkout.pay("£14.40").tap();
  await expect(checkout.problem("Your Visa ending 0005 expired in 11/2025. Choose another card.")).toBeVisible();
  await checkout.card("Mastercard ending 4444, expires 08/2028").tap();
  await checkout.pay("£14.40").tap();
  await expect(checkout.confirmed(1001)).toBeVisible();
});
