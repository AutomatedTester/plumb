// The cart service serves the built web client on its own origin, so the
// client reaches /api with no cross-origin requests.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { findPostgres, startPostgres, type Postgres } from "../scripts/postgres.ts";
import { venvPython } from "../scripts/pricing.ts";
import { startCart, startPricing, type Running } from "../scripts/services.ts";

const found = findPostgres();
const skip = "missing" in found && process.env["PLUMB_REQUIRE_POSTGRES"] !== "1" ? found.missing : false;

let pg: Postgres | undefined;
let pricing: Running | undefined;
let cart: Running | undefined;

before(async () => {
  if (skip) return;
  if ("missing" in found) throw new Error(found.missing);
  venvPython();
  pg = await startPostgres(found.bin);
  pg.createDatabase("pricing");
  pg.createDatabase("cart");
  pricing = await startPricing(pg.url("pricing"));
  cart = await startCart(pg.url("cart"), pricing.url);
});

after(async () => {
  await cart?.stop();
  await pricing?.stop();
  pg?.stop();
});

test("the page and its script are served from dist/web", { skip }, async () => {
  const page = await fetch(new URL("/", cart!.url));
  assert.equal(page.status, 200);
  assert.match(page.headers.get("content-type") ?? "", /^text\/html/);
  assert.match(await page.text(), /<script type="module" src="main.js">/);
  const script = await fetch(new URL("/main.js", cart!.url));
  assert.equal(script.status, 200);
  assert.match(script.headers.get("content-type") ?? "", /^text\/javascript/);
});

test("nothing outside dist/web is served", { skip }, async () => {
  for (const path of ["/../package.json", "/%2e%2e/package.json", "/nothing.js"]) {
    const r = await fetch(new URL(path, cart!.url));
    assert.equal(r.status, 404, path);
  }
});
