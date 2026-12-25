"""What a basket comes to. Amounts are whole pence."""

from dataclasses import dataclass

VAT_PERCENT = 20


@dataclass(frozen=True)
class Quote:
    subtotal: int
    discount: int
    vat: int
    total: int


def percentage(amount, percent):
    """``percent`` of ``amount``, with half a penny rounded up."""
    return (amount * percent + 50) // 100


def quote(subtotal, discount_percent=0):
    """The discount comes off first, and VAT is added to what is left."""
    discount = percentage(subtotal, discount_percent)
    vat = percentage(subtotal - discount, VAT_PERCENT)
    return Quote(subtotal, discount, vat, total=subtotal - discount + vat)
