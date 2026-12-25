// What the returns API does, whichever framework it is written in. Each
// sample is one: customers send orders back, and a carrier, whose API is
// another company's, books a label for each parcel.
import assert from "node:assert/strict";
import type { NetworkBody, Session } from "../../../../client/ts/src/index.ts";
import { suite } from "./harness.ts";

const LABELS = "https://api.parcels.example/v1/labels";
const asked = {
  order: 1001,
  email: "sam@example.com",
  reason: "damaged",
  items: [
    { sku: "FILTERS-100", quantity: 2 },
    { sku: "MUG", quantity: 1 },
  ],
};

interface Reply {
  status: number;
  headers: Record<string, string>;
  body: any;
}

/** The suite, against the sample on `stack`, which is the service `returns-<stack>`. */
export function returnsSuite(stack: string): void {
  const test = suite();
  const service = `returns-${stack}`;

  async function ask(session: Session, method: string, path: string, body?: unknown): Promise<Reply> {
    const reply = await session.send(service, { method, path, ...(body === undefined ? {} : { body }) });
    assert.equal(reply.outcome, "answered");
    return reply as unknown as Reply;
  }

  /** The steps of the requests that asked the carrier for a label. */
  async function booked(session: Session, phase: NetworkBody["phase"]): Promise<NetworkBody[]> {
    const { events } = await session.timeline({ streams: ["network"] });
    return events.map((e) => e.body as unknown as NetworkBody).filter((b) => b.url === LABELS && b.phase === phase);
  }

  test(`${stack}: a return is stored, and its parcel booked with the carrier`, async (session) => {
    const created = await ask(session, "POST", "/returns", asked);
    assert.equal(created.status, 201, JSON.stringify(created.body));
    assert.equal(created.headers["location"], "/returns/1");
    assert.deepEqual(created.body, {
      id: 1,
      ...asked,
      status: "awaiting_parcel",
      label_url: "https://labels.parcels.example/PX-1.pdf",
      created_at: "2026-01-01T09:00:00.000Z",
      received_at: null,
    });

    assert.equal((await booked(session, "request")).length, 1);
    assert.deepEqual((await ask(session, "GET", "/returns/1")).body, created.body);
    assert.deepEqual((await ask(session, "GET", "/returns?order=1001")).body, { returns: [created.body] });
    assert.deepEqual((await ask(session, "GET", "/returns?order=1002")).body, { returns: [] });
  });

  test(`${stack}: what a request does is in its trace`, async (session) => {
    await ask(session, "POST", "/returns", asked);
    const { events } = await session.timeline({ streams: ["service", "network"] });
    const insert = events.find((e) => /^INSERT INTO "?returns"?/i.test((e.body as { statement?: string }).statement ?? ""));
    assert.ok(insert, "the insert is recorded");
    const label = events.find((e) => (e.body as { url?: string }).url === LABELS);
    assert.equal(label?.origin?.trace_id, insert.origin?.trace_id);
  });

  test(`${stack}: an order has one return under way`, async (session) => {
    await ask(session, "POST", "/returns", asked);
    assert.equal((await ask(session, "POST", "/returns", asked)).status, 409);
    assert.equal((await ask(session, "POST", "/returns/1/received")).status, 200);
    assert.equal((await ask(session, "POST", "/returns/1/received")).status, 409);
    const again = await ask(session, "POST", "/returns", asked);
    assert.equal(again.status, 201);
    const { returns } = (await ask(session, "GET", "/returns?order=1001")).body;
    assert.deepEqual(
      returns.map((one: { status: string }) => one.status),
      ["awaiting_parcel", "received"],
    );
  });

  test(`${stack}: a parcel is received at the time the clock shows`, async (session) => {
    await ask(session, "POST", "/returns", asked);
    await session.caller.call("clock.advance", { session: session.id, ms: 3 * 24 * 3_600_000 });
    const received = await ask(session, "POST", "/returns/1/received");
    assert.equal(received.body.status, "received");
    assert.equal(received.body.received_at, "2026-01-04T09:00:00.000Z");
  });

  test(`${stack}: a return that is not valid is refused, and the carrier hears nothing`, async (session) => {
    const refused = await ask(session, "POST", "/returns", { ...asked, reason: "bored", items: [] });
    assert.ok(refused.status === 400 || refused.status === 422, String(refused.status));
    const said = JSON.stringify(refused.body);
    for (const field of ["reason", "items"]) assert.ok(said.includes(field), said);
    assert.equal((await ask(session, "GET", "/returns/1")).status, 404);
    await session.history.never({ stream: "network", url: LABELS });
  });

  test(`${stack}: a return stands while the carrier is down`, async (session) => {
    const reply = await session.send(service, { method: "POST", path: "/returns", body: asked });
    // It asks the carrier again after a time that only the clock brings.
    assert.equal(reply.outcome, "pending");
    await session.caller.call("clock.advance", { session: session.id, ms: 60_000 });
    const { body } = await ask(session, "GET", "/returns/1");
    assert.deepEqual([body.status, body.label_url], ["label_pending", null]);
    assert.deepEqual(
      (await booked(session, "response")).map((b) => b.status),
      [503, 503, 503],
    );
  });
}
