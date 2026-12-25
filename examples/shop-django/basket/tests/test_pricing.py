from django.test import SimpleTestCase

from basket.pricing import Quote, percentage, quote


class PricingTests(SimpleTestCase):
    def test_the_discount_comes_off_before_vat(self):
        self.assertEqual(quote(3250, 10), Quote(subtotal=3250, discount=325, vat=585, total=3510))

    def test_nothing_costs_nothing(self):
        self.assertEqual(quote(0), Quote(0, 0, 0, 0))

    def test_half_a_penny_rounds_up(self):
        self.assertEqual(percentage(5, 10), 1)
        self.assertEqual(percentage(4, 10), 0)
        self.assertEqual(percentage(25, 10), 3)
