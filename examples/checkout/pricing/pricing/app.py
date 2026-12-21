"""The pricing service's HTTP API.

    GET  /healthz   200 once the database answers
    GET  /products  the catalogue, in display order
    POST /quote     {lines: [{sku, quantity}], code?} -> the priced quote,
                    or 422 with {error, ...} saying why it was refused;
                    400 bad_json for a body that is not a JSON object
"""

from aiohttp import web

from .quote import QuoteError, quote

STORE = web.AppKey("store", object)


async def healthz(request):
    await request.app[STORE].ready()
    return web.json_response({"ok": True})


async def products(request):
    listed = await request.app[STORE].products()
    return web.json_response(
        {"products": [{"sku": p.sku, "name": p.name, "unit_cents": p.unit_cents} for p in listed]}
    )


async def quote_handler(request):
    try:
        body = await request.json()
    except ValueError:  # not JSON, or not UTF-8
        return web.json_response({"error": "bad_json"}, status=400)
    if not isinstance(body, dict):
        return web.json_response({"error": "bad_json"}, status=400)
    store = request.app[STORE]
    code = body.get("code")
    if code is not None and not isinstance(code, str):
        return web.json_response({"error": "bad_code"}, status=422)
    try:
        catalogue = {p.sku: p for p in await store.products()}
        tiers = await store.tiers(code) if code is not None else ()
        return web.json_response(quote(body.get("lines"), catalogue, code, tiers))
    except QuoteError as e:
        return web.json_response(e.body, status=422)


def make_app(store):
    app = web.Application()
    app[STORE] = store
    app.router.add_get("/healthz", healthz)
    app.router.add_get("/products", products)
    app.router.add_post("/quote", quote_handler)
    return app
