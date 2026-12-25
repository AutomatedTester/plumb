from concurrent.futures import ThreadPoolExecutor

from django.db import connection
from django.test import TestCase, TransactionTestCase
from django_tasks_db.models import DBTaskResult

from catalogue.models import Product
from orders.checkout import CardExpired, NothingToBuy
from orders.models import Order

from .helpers import basket_of, buy, stock


class PlaceOrderTests(TestCase):
    def test_an_order_keeps_what_was_bought_as_it_was(self):
        basket = basket_of(MUG=2, BEANS=1)
        basket.code = "welcome10"
        basket.save()
        order = buy(basket)
        Product.objects.update(price=1, name="Changed")
        order.refresh_from_db()
        self.assertEqual([str(item) for item in order.items.all()], ["2 × Enamel mug", "1 × House blend beans, 250 g"])
        self.assertEqual((order.subtotal, order.discount, order.vat, order.total), (3250, 325, 585, 3510))
        self.assertEqual((order.discount_code, order.discount_percent), ("WELCOME10", 10))
        self.assertEqual(order.paid_with, "Visa ending 4242")

    def test_paying_twice_for_a_basket_places_one_order(self):
        basket = basket_of(MUG=1)
        self.assertEqual(buy(basket), buy(basket))
        self.assertEqual(Order.objects.count(), 1)
        self.assertEqual(DBTaskResult.objects.count(), 1)

    def test_an_expired_card_pays_for_nothing(self):
        with self.assertRaises(CardExpired):
            buy(basket_of(MUG=1), last4="0005")
        self.assertEqual(Order.objects.count(), 0)

    def test_an_empty_basket_is_no_order(self):
        with self.assertRaises(NothingToBuy):
            buy(basket_of())


class PayingAtOnceTests(TransactionTestCase):
    def setUp(self):
        stock()

    def test_two_payments_at_the_same_time_place_one_order(self):
        basket = basket_of(MUG=1)

        def pay(_):
            try:
                return buy(basket).number
            finally:
                connection.close()

        with ThreadPoolExecutor(4) as pool:
            numbers = set(pool.map(pay, range(4)))
        self.assertEqual(len(numbers), 1)
        self.assertEqual(Order.objects.count(), 1)


class NumberTests(TestCase):
    def test_orders_are_numbered_from_1001(self):
        with connection.cursor() as cursor:
            # No test puts the sequence back, so this reads how it is set up.
            cursor.execute("SELECT start_value FROM pg_sequences WHERE sequencename = 'orders_order_number_seq'")
            self.assertEqual(cursor.fetchone(), (1001,))
