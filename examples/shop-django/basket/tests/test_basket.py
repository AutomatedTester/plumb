from django.test import TestCase

from basket.models import Basket, TooMany
from catalogue.models import Product


class BasketTests(TestCase):
    @classmethod
    def setUpTestData(cls):
        cls.basket = Basket.objects.create()
        cls.beans = Product.objects.get(sku="BEANS-250")
        cls.mug = Product.objects.get(sku="MUG")
        cls.grinder = Product.objects.get(sku="GRINDER")

    def lines(self):
        return [str(line) for line in self.basket.lines()]

    def test_adding_a_product_again_adds_to_its_line(self):
        self.basket.add(self.mug, 2)
        self.basket.add(self.beans)
        self.basket.add(self.mug)
        self.assertEqual(self.lines(), ["3 × Enamel mug", "1 × House blend beans, 250 g"])
        self.assertEqual(self.basket.count(), 4)

    def test_one_fewer_than_one_removes_the_line(self):
        self.basket.add(self.mug)
        self.basket.add(self.mug, -1)
        self.assertEqual(self.lines(), [])
        self.assertEqual(self.basket.count(), 0)

    def test_taking_out_what_is_not_there_changes_nothing(self):
        self.basket.add(self.mug, -1)
        self.assertEqual(self.lines(), [])

    def test_holds_ninety_nine_of_a_product(self):
        self.basket.add(self.mug, 98)
        self.basket.add(self.mug)
        with self.assertRaises(TooMany):
            self.basket.add(self.mug)
        self.assertEqual(self.lines(), ["99 × Enamel mug"])

    def test_a_code_gives_the_discount_its_subtotal_has_earned(self):
        self.basket.code = "bulk"
        self.basket.add(self.mug, 4)
        self.assertIsNone(self.basket.discount())
        self.assertEqual(self.basket.quote().discount, 0)
        self.basket.add(self.beans)
        self.assertEqual(self.basket.discount().percent, 5)
        self.basket.add(self.grinder, 2)
        self.assertEqual(self.basket.discount().percent, 10)
        self.assertEqual(self.basket.quote().subtotal, 13640)
        self.assertEqual(self.basket.quote().discount, 1364)
