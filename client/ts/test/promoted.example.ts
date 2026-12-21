// @live plumb-daemon: the daemon that runs this test's app in its world.
// Promoted by session.promote from run r-example: `plumb query r-example`, or the live view at #run=r-example.
import { expect, promoted } from "../src/index.ts";

promoted(
  "pays by card",
  async (session) => {
    await session.open("http://localhost:8080/checkout");
    await session.app.role("textbox", "Card \"number\"").type("4242 4242");
    await session.app.role("dialog", "Payment").role("button", "Pay").tap();
    await session.caller.call("clock.advance", { session: session.id, ms: 600000 });
    await expect(session.app.role("status")).toBeVisible();
    await expect(session.app.role("status")).toHaveName("Paid");
    await session.history.once({ method: "POST", stream: "network", url: "/api/pay" });
    await session.history.before(session.app.role("dialog", "Payment").role("button", "Pay"), { stream: "network", url: "/api/pay" });
  },
  { test: "@app/suite::pays by card" },
);
