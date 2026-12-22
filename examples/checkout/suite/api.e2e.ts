// @live plumb-daemon: a real Plumb daemon runs both services, on Postgres databases of their own, with no browser.
// The checkout's HTTP API, end to end across its services.
import assert from "node:assert/strict";
import type { Session } from "../../../client/ts/src/index.ts";
import { apiSuite, apiTest as test } from "../harness/harness.ts";

const { start, finish, compare } = apiSuite();

const receipt = { stream: "service", process: "service:cart", kind: "job", job: "order-email" } as const;

/** What a request answered: its status and its JSON body. */
async function ask(session: Session, method: string, path: string, body?: unknown): Promise<{ seq: number; status: number; body: any }> {
  const reply = await session.send("cart", { method, path, ...(body === undefined ? {} : { body }) });
  assert.equal(reply.outcome, "answered");
  return reply as { seq: number; status: number; body: any };
}

/** A new cart holding two enamel mugs. */
async function cartOfMugs(session: Session): Promise<string> {
  const { body } = await ask(session, "POST", "/api/carts");
  const cart = `/api/carts/${body.cart.id}`;
  assert.equal((await ask(session, "PUT", `${cart}/items/MUG`, { quantity: 2 })).status, 200);
  return cart;
}

test("API: paying for a cart prices it once and queues its receipt", async () => {
  const session = await start();
  const cart = await cartOfMugs(session);
  const { body: saved } = await ask(session, "GET", "/api/cards");
  const paid = await ask(session, "POST", `${cart}/checkout`, { card: saved.cards[0].id });
  assert.equal(paid.status, 201);
  assert.equal(paid.body.order.total_cents, 2880);
  assert.equal(paid.body.order.email.status, "queued", "the reply does not race the job");
  assert.equal(paid.body.order.placed_at, "2026-01-01T09:00:00.000Z");

  // From the payment on: filling the cart priced it too.
  const { events } = await session.timeline({ streams: ["service"], from_seq: paid.seq });
  const quotes = events.filter((e) => e.origin?.process === "service:pricing" && (e.body as { phase?: string }).phase === "received");
  assert.deepEqual(quotes.map((e) => (e.body as { path?: string }).path), ["/quote"]);

  await session.history.once({ ...receipt, phase: "queued" });
  await session.history.once({ ...receipt, phase: "finished" });
  const { body } = await ask(session, "GET", `/api/orders/${paid.body.order.number}`);
  assert.deepEqual(body.order.email, { to: "sam@example.com", status: "sent" });
});

test("API: an expired card is refused, and no receipt is queued", async () => {
  const session = await start();
  const cart = await cartOfMugs(session);
  const { body: saved } = await ask(session, "GET", "/api/cards");
  const expired = saved.cards.find((card: { expired: boolean }) => card.expired);
  const refused = await ask(session, "POST", `${cart}/checkout`, { card: expired.id });
  assert.equal(refused.status, 402);
  assert.equal(refused.body.error, "card_expired");
  await session.history.never({ ...receipt });
});

test("API: a code pricing refuses leaves the cart as it was", async () => {
  const session = await start();
  const cart = await cartOfMugs(session);
  const refused = await ask(session, "PUT", `${cart}/code`, { code: "nope" });
  assert.equal(refused.status, 422);
  assert.equal(refused.body.error, "unknown_code");
  const { body } = await ask(session, "GET", cart);
  assert.equal(body.cart.code, null);
});

test("API: with pricing cut off, the cart says so and takes no payment, the same way every time", async () => {
  const runs: string[] = [];
  for (const _ of ["one run", "another"]) {
    const session = await start();
    const refused = await ask(session, "POST", "/api/carts");
    assert.equal(refused.status, 502);
    assert.equal(refused.body.error, "pricing_unavailable");
    // What needs no prices still works.
    assert.equal((await ask(session, "GET", "/api/cards")).status, 200);
    await session.history.never({ stream: "service", process: "service:pricing", kind: "request" });
    await session.history.never({ ...receipt });
    runs.push(session.run!);
    await finish();
  }
  assert.equal((await compare(runs[1]!, runs[0]!)).outcome, "same");
});
