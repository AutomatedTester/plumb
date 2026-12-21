# The checkout: Plumb's reference app

A small checkout built to be tested, not to be clever. Plumb climbs its
adoption ladder on it, as it did on its own live view, with services
behind the client written in more than one language.

| Part | Here | What it is |
| --- | --- | --- |
| Pricing service | `pricing/` | Python (asyncio, aiohttp, asyncpg). Quotes a cart's lines: the catalogue, discount codes with tiers, VAT. |
| Databases | `db/<name>/migrations` | One Postgres database per service, built by applying its `.sql` files in name order. |

Amounts are whole pence. A discount comes off the subtotal, then 20% VAT
is added to what is left; every percentage rounds half up.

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
npm test -w @plumb/checkout        # the Python unit tests (pytest), then the services against a real Postgres
```

The build needs `python3` (or `PLUMB_PYTHON`). Only the dependencies in
`pricing/pyproject.toml` are installed; the service runs from its source
directory. The environment and Python's bytecode cache live in `dist/`, so
running the service never changes what the build graph hashes.

The tests against Postgres start a throwaway server of their own (see
`scripts/postgres.ts`): Postgres from `PLUMB_POSTGRES_BIN`, `pg_config` or
`/usr/lib/postgresql/<version>/bin`. Postgres will not run as root. Without
a usable Postgres those tests skip, unless `PLUMB_REQUIRE_POSTGRES=1`.
