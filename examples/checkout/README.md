# The checkout: Plumb's reference app

A small checkout built to be tested, not to be clever. Plumb climbs its
adoption ladder on it, as it did on its own live view, with services
behind the client written in more than one language.

| Part | Here | What it is |
| --- | --- | --- |
| Cart service | `cart/` | Node.js (`node:http`, `pg`). Carts, saved cards, orders, and a job queue in Postgres that emails each order's receipt. Calls pricing for every price. |
| Pricing service | `pricing/` | Python (asyncio, aiohttp, asyncpg). Quotes a cart's lines: the catalogue, discount codes with tiers, VAT. |
| Databases | `db/<name>/migrations` | One Postgres database per service, built by applying its `.sql` files in name order. |

Amounts are whole pence. A discount comes off the subtotal, then 20% VAT
is added to what is left; every percentage rounds half up.

## The cart service

```
GET    /healthz                   200 once its database answers
GET    /api/products              the catalogue, from pricing
POST   /api/carts                 201 {cart}: a new, empty cart
GET    /api/carts/:id             {cart}: {id, code, code_refused, quote}
PUT    /api/carts/:id/items/:sku  {quantity}: 0 removes the line
PUT    /api/carts/:id/code        {code}: applies a discount code
DELETE /api/carts/:id/code        removes it
GET    /api/cards                 the customer's saved cards, and which have expired
POST   /api/carts/:id/checkout    {card}: 201 {order}; 402 card_expired, 409 cart_empty or cart_closed
GET    /api/orders/:number        {order}, with its receipt's status: queued, sent or failed
```

It reads `PORT`, `DATABASE_URL` and `PLUMB_SERVICE_PRICING_URL`, the only
way it reaches pricing, so every call between the two passes through
Plumb's world. `MAIL_URL`, when set, is a mail provider it POSTs each
receipt to (`{to, subject, text}`); either way the receipt is recorded in
the `emails` table. It prints `cart listening on <url>`.

Paying places the order and enqueues its receipt in one transaction, and
every change to a cart takes the cart's row lock, so a change lands
before the order or is refused with 409 `cart_closed`. The
queue (`cart/src/queue.ts`) is a Postgres table: a job is claimed with
`FOR UPDATE SKIP LOCKED` and runs at least once (a receipt already
recorded is not sent again), and a failed job waits for the service's
periodic work, `order-email-retry`, every 10 minutes
(`ORDER_EMAIL_RETRY_MS`), up to 5 attempts. For now that is a plain
`setInterval`; once the Node.js service probe exists, the service declares
it to the probe by that name, so settling does not wait for it. Times come from the service's
own clock, never Postgres's `now()`, so a virtual clock decides them, as
it decides which cards have expired. The one customer, Sam Taylor, has
three saved cards: a Visa ending 4242, a Mastercard ending 4444 and a Visa
ending 0005 that expired in November 2025.

```toml
[services.cart]
start = ["node", "src/server.ts"]
dir = "examples/checkout/cart"
runtime = "node"
port = 4001
database = "cart"
ready = "/healthz"
periodic = [{ name = "order-email-retry", every_ms = 600000 }]

[databases.cart]
engine = "postgres"
migrations = "examples/checkout/db/cart/migrations"
```

## The pricing service

```
GET  /healthz   200 once its database answers
GET  /products  {products: [{sku, name, unit_cents}]}, in display order
POST /quote     {lines: [{sku, quantity}], code?}
                -> {lines, subtotal_cents, discount, tax_cents, total_cents, currency}
                -> 422 {error, ...}: unknown_sku, unknown_code, code_needs_more, bad_lines, bad_code
                -> 400 {error: "bad_json"}: the body is not a JSON object
```

It reads `PORT` (`0` picks a free one) and `DATABASE_URL`, as Plumb sets
them (`spec/services.md`), and prints `pricing listening on <url>` once it
accepts connections. In `plumb.toml` it is declared with the environment's
interpreter, which holds its dependencies, and with Python's bytecode kept
out of the source tree (the build graph hashes every file under the
package except `dist/`):

```toml
[services.pricing]
start = ["../dist/pricing-venv/bin/python", "-m", "pricing"]
dir = "examples/checkout/pricing"
runtime = "python"
port = 4002
database = "pricing"
ready = "/healthz"
env = { PYTHONPYCACHEPREFIX = "../dist/pycache" }

[databases.pricing]
engine = "postgres"
migrations = "examples/checkout/db/pricing/migrations"
```

Each service has its own database, so migrations live under
`db/<database>/migrations`.

## Building and testing

```sh
npm run build -w @plumb/checkout   # makes dist/pricing-venv with the pricing service's dependencies
npm test -w @plumb/checkout        # the Python unit tests (pytest), then both services and the queue against a real Postgres
```

The build needs `python3` (or `PLUMB_PYTHON`). Only the dependencies in
`pricing/pyproject.toml` are installed; the service runs from its source
directory. The environment and Python's bytecode cache live in `dist/`, so
running the service never changes what the build graph hashes.

The tests against Postgres start a throwaway server of their own (see
`scripts/postgres.ts`): Postgres from `PLUMB_POSTGRES_BIN`, `pg_config` or
`/usr/lib/postgresql/<version>/bin`. Postgres will not run as root. Without
a usable Postgres those tests skip, unless `PLUMB_REQUIRE_POSTGRES=1`.
