import unittest

from aiohttp.test_utils import AioHTTPTestCase

from pricing.app import make_app
from pricing.quote import Product, Tier


class FakeStore:
    """The store's interface, over fixed data instead of Postgres."""

    def __init__(self):
        self.tier_lookups = []

    async def ready(self):
        return True

    async def products(self):
        return [Product("BEANS-250", "House blend beans, 250 g", 850), Product("MUG", "Enamel mug", 1200)]

    async def tiers(self, code):
        self.tier_lookups.append(code)
        return [Tier(0, 10)] if code == "WELCOME10" else []


class AppTest(AioHTTPTestCase):
    async def get_application(self):
        self.store = FakeStore()
        return make_app(self.store)

    async def test_healthz_answers_once_the_store_is_ready(self):
        async with self.client.get("/healthz") as r:
            self.assertEqual(r.status, 200)
            self.assertEqual(await r.json(), {"ok": True})

    async def test_products_lists_the_catalogue_in_order(self):
        async with self.client.get("/products") as r:
            self.assertEqual(r.status, 200)
            body = await r.json()
        self.assertEqual(
            body,
            {
                "products": [
                    {"sku": "BEANS-250", "name": "House blend beans, 250 g", "unit_cents": 850},
                    {"sku": "MUG", "name": "Enamel mug", "unit_cents": 1200},
                ]
            },
        )

    async def test_quote_prices_the_lines_with_the_code(self):
        async with self.client.post("/quote", json={"lines": [{"sku": "MUG", "quantity": 2}], "code": "WELCOME10"}) as r:
            self.assertEqual(r.status, 200)
            body = await r.json()
        self.assertEqual(body["subtotal_cents"], 2400)
        self.assertEqual(body["discount"], {"code": "WELCOME10", "percent": 10, "cents": 240})
        self.assertEqual(body["total_cents"], 2592)
        self.assertEqual(self.store.tier_lookups, ["WELCOME10"])

    async def test_quote_without_a_code_looks_up_no_tiers(self):
        async with self.client.post("/quote", json={"lines": [{"sku": "MUG", "quantity": 1}]}) as r:
            self.assertEqual(r.status, 200)
        self.assertEqual(self.store.tier_lookups, [])

    async def test_a_refused_quote_is_422_with_the_reason(self):
        async with self.client.post("/quote", json={"lines": [{"sku": "MUG", "quantity": 1}], "code": "NOPE"}) as r:
            self.assertEqual(r.status, 422)
            self.assertEqual(await r.json(), {"error": "unknown_code", "code": "NOPE"})

    async def test_a_body_that_is_not_json_is_400(self):
        async with self.client.post("/quote", data=b"lines") as r:
            self.assertEqual(r.status, 400)
            self.assertEqual(await r.json(), {"error": "bad_json"})

    async def test_a_body_that_is_not_utf8_is_400(self):
        async with self.client.post("/quote", data=b"\xff", headers={"content-type": "application/json"}) as r:
            self.assertEqual(r.status, 400)
            self.assertEqual(await r.json(), {"error": "bad_json"})

    async def test_lines_must_be_a_list(self):
        async with self.client.post("/quote", json={"lines": "MUG"}) as r:
            self.assertEqual(r.status, 422)
            self.assertEqual((await r.json())["error"], "bad_lines")


if __name__ == "__main__":
    unittest.main()
