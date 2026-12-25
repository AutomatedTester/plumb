import uuid

from django.core.validators import MaxValueValidator, MinValueValidator
from django.db import models, transaction

from catalogue.models import Product

from .pricing import quote

MOST_OF_ONE = 99


class DiscountQuerySet(models.QuerySet):
    def for_code(self, code):
        return self.filter(code__iexact=code.strip())


class Discount(models.Model):
    """What a code takes off from some subtotal up. A code may have several."""

    code = models.CharField(max_length=30)
    minimum = models.PositiveIntegerField("from a subtotal of", default=0, help_text="In pence.")
    percent = models.PositiveSmallIntegerField(validators=[MinValueValidator(1), MaxValueValidator(100)])

    objects = DiscountQuerySet.as_manager()

    class Meta:
        ordering = ["code", "minimum"]
        constraints = [models.UniqueConstraint(fields=["code", "minimum"], name="one_discount_from_each_subtotal")]

    def __str__(self):
        return f"{self.code} ({self.percent}%)"


class TooMany(Exception):
    """More of one product than a basket holds."""


class Basket(models.Model):
    """What a browser is about to buy: its session has the id."""

    id = models.UUIDField(primary_key=True, default=uuid.uuid4, editable=False)
    code = models.CharField("discount code", max_length=30, blank=True)
    created_at = models.DateTimeField(auto_now_add=True)

    def __str__(self):
        return str(self.id)

    @transaction.atomic
    def add(self, product, quantity=1):
        """Adds to the product's line, or takes from it when ``quantity`` is
        less than nothing. A line of none is removed."""
        # Two requests at once take turns.
        Basket.objects.select_for_update().get(pk=self.pk)
        item = self.items.filter(product=product).first() or BasketItem(basket=self, product=product, quantity=0)
        item.quantity += quantity
        if item.quantity > MOST_OF_ONE:
            raise TooMany
        if item.quantity > 0:
            item.save()
        elif item.pk:
            item.delete()

    def lines(self):
        return self.items.select_related("product")

    def count(self):
        return self.items.aggregate(count=models.Sum("quantity", default=0))["count"]

    def subtotal(self):
        return sum(line.total for line in self.lines())

    def discount(self):
        """The discount the basket's code gives it now, if any: taking things
        out can leave too little for it."""
        if self.code:
            return Discount.objects.for_code(self.code).filter(minimum__lte=self.subtotal()).last()

    def quote(self):
        discount = self.discount()
        return quote(self.subtotal(), discount.percent if discount else 0)


class BasketItem(models.Model):
    basket = models.ForeignKey(Basket, on_delete=models.CASCADE, related_name="items")
    product = models.ForeignKey(Product, on_delete=models.PROTECT, related_name="+")
    quantity = models.PositiveSmallIntegerField()

    class Meta:
        ordering = ["id"]
        constraints = [
            models.UniqueConstraint(fields=["basket", "product"], name="one_line_for_each_product"),
            models.CheckConstraint(
                condition=models.Q(quantity__range=(1, MOST_OF_ONE)), name="basket_item_quantity_in_range"
            ),
        ]

    def __str__(self):
        return f"{self.quantity} × {self.product}"

    @property
    def total(self):
        return self.quantity * self.product.price
