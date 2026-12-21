import unittest

from pricing.quote import Product, QuoteError, Tier, quote

PRODUCTS = {
    "BEANS-250": Product("BEANS-250", "House blend beans, 250 g", 850),
    "MUG": Product("MUG", "Enamel mug", 1200),
    "GRINDER": Product("GRINDER", "Hand grinder", 3995),
}


class QuoteTest(unittest.TestCase):
    def test_lines_are_priced_and_vat_is_added(self):
        q = quote([{"sku": "BEANS-250", "quantity": 2}, {"sku": "MUG", "quantity": 1}], PRODUCTS)
        self.assertEqual(
            q["lines"],
            [
                {"sku": "BEANS-250", "name": "House blend beans, 250 g", "quantity": 2, "unit_cents": 850, "line_cents": 1700},
                {"sku": "MUG", "name": "Enamel mug", "quantity": 1, "unit_cents": 1200, "line_cents": 1200},
            ],
        )
        self.assertEqual(q["subtotal_cents"], 2900)
        self.assertIsNone(q["discount"])
        self.assertEqual(q["tax_cents"], 580)
        self.assertEqual(q["total_cents"], 3480)
        self.assertEqual(q["currency"], "GBP")

    def test_an_empty_cart_costs_nothing(self):
        q = quote([], PRODUCTS)
        self.assertEqual((q["subtotal_cents"], q["tax_cents"], q["total_cents"]), (0, 0, 0))

    def test_the_highest_tier_the_subtotal_reaches_applies(self):
        tiers = [Tier(5000, 5), Tier(10000, 10)]
        q = quote([{"sku": "GRINDER", "quantity": 2}], PRODUCTS, code="BULK", tiers=tiers)
        self.assertEqual(q["subtotal_cents"], 7990)
        self.assertEqual(q["discount"], {"code": "BULK", "percent": 5, "cents": 400})
        self.assertEqual(q["tax_cents"], 1518)
        self.assertEqual(q["total_cents"], 9108)

    def test_amounts_round_half_up_to_the_penny(self):
        # 10% of 850 is 85; VAT on 765 is 153. 10% of 1995 would be 199.5.
        q = quote([{"sku": "BEANS-250", "quantity": 1}], PRODUCTS, code="WELCOME10", tiers=[Tier(0, 10)])
        self.assertEqual(q["discount"]["cents"], 85)
        self.assertEqual(q["tax_cents"], 153)
        products = {"X": Product("X", "X", 1995)}
        q = quote([{"sku": "X", "quantity": 1}], products, code="WELCOME10", tiers=[Tier(0, 10)])
        self.assertEqual(q["discount"]["cents"], 200)

    def test_an_unknown_code_is_refused(self):
        with self.assertRaises(QuoteError) as e:
            quote([{"sku": "MUG", "quantity": 1}], PRODUCTS, code="NOPE", tiers=[])
        self.assertEqual(e.exception.body, {"error": "unknown_code", "code": "NOPE"})

    def test_a_code_below_its_lowest_tier_says_how_much_more_is_needed(self):
        with self.assertRaises(QuoteError) as e:
            quote([{"sku": "MUG", "quantity": 1}], PRODUCTS, code="BULK", tiers=[Tier(5000, 5), Tier(10000, 10)])
        self.assertEqual(e.exception.body, {"error": "code_needs_more", "code": "BULK", "min_subtotal_cents": 5000})

    def test_an_unknown_product_is_refused(self):
        with self.assertRaises(QuoteError) as e:
            quote([{"sku": "TEAPOT", "quantity": 1}], PRODUCTS)
        self.assertEqual(e.exception.body, {"error": "unknown_sku", "sku": "TEAPOT"})

    def test_quantities_are_whole_numbers_from_1_to_99(self):
        for bad in (0, 100, 1.5, "2", True, None):
            with self.subTest(quantity=bad), self.assertRaises(QuoteError) as e:
                quote([{"sku": "MUG", "quantity": bad}], PRODUCTS)
            self.assertEqual(e.exception.body["error"], "bad_lines")

    def test_a_product_appears_once(self):
        with self.assertRaises(QuoteError) as e:
            quote([{"sku": "MUG", "quantity": 1}, {"sku": "MUG", "quantity": 2}], PRODUCTS)
        self.assertEqual(e.exception.body, {"error": "bad_lines", "detail": "MUG appears more than once"})


if __name__ == "__main__":
    unittest.main()
