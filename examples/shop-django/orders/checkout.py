from django.db import transaction

from basket.models import Basket

from .models import Order, OrderItem
from .tasks import send_receipt


class CardExpired(Exception):
    pass


class NothingToBuy(Exception):
    pass


@transaction.atomic
def place_order(basket, customer, card, delivery):
    """Pays for a basket. Paying again, from another tab or by a second
    press of the button, gives the order there is."""
    basket = Basket.objects.select_for_update().get(pk=basket.pk)
    if placed := Order.objects.filter(basket=basket).first():
        return placed
    lines = basket.lines()
    if not lines:
        raise NothingToBuy
    if card.expired:
        raise CardExpired

    quote = basket.quote()
    discount = basket.discount()
    order = Order.objects.create(
        customer=customer,
        basket=basket,
        subtotal=quote.subtotal,
        discount_code=discount.code if discount else "",
        discount_percent=discount.percent if discount else 0,
        discount=quote.discount,
        vat=quote.vat,
        total=quote.total,
        paid_with=str(card),
        **delivery,
    )
    OrderItem.objects.bulk_create(
        OrderItem(
            order=order,
            sku=line.product.sku,
            name=line.product.name,
            price=line.product.price,
            quantity=line.quantity,
        )
        for line in lines
    )
    send_receipt.enqueue(order.number)
    return order
