// @live plumb-daemon: a real Plumb daemon runs one service at a time, sent the requests its tapes hold.
// The services' contracts with each other and with the page. `npm run e2e`
// runs this file first and stops if it fails, so a service that changed the
// shape of what it says is reported by its contract and not by a client test.
import assert from "node:assert/strict";
import { apiSuite, tapelessTest } from "../harness/harness.ts";

const { contract } = apiSuite();

/** Checks that what a service says still has its recorded shape: what it
 * answers (receiver) or what it asks other services (sender). */
async function keeps(service: string, direction: "receiver" | "sender"): Promise<void> {
  const { outcome, checked, findings } = await contract(service, direction);
  assert.equal(outcome, "pass", findings.map((f) => `${f.tape} entry ${f.entry}: ${f.line}`).join("\n"));
  assert.ok(checked > 0);
}

tapelessTest("contract: pricing answers the cart as it did when its tapes were recorded", () => keeps("pricing", "receiver"));

tapelessTest("contract: the cart answers the page as it did when its tapes were recorded", () => keeps("cart", "receiver"));

tapelessTest("contract: the cart asks pricing as it did when its tapes were recorded", () => keeps("cart", "sender"));
