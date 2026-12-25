"""What the API reads and answers."""

import re
from datetime import datetime
from typing import Annotated, Any

from pydantic import AfterValidator, BaseModel, ConfigDict, Field, StringConstraints, computed_field

from app.models import MOST_OF_ONE, Receipt


class Read(BaseModel):
    model_config = ConfigDict(from_attributes=True)


def no_nul(text: str) -> str:
    """Postgres keeps none."""
    if "\0" in text:
        raise ValueError("has a NUL")
    return text


Word = Annotated[str, AfterValidator(no_nul)]
Line = Annotated[str, StringConstraints(strip_whitespace=True, min_length=1), AfterValidator(no_nul)]
# An id or a number that the database could have.
Id = Annotated[int, Field(ge=1, le=2**31 - 1)]


def tidy_postcode(postcode: str) -> str:
    found = re.fullmatch(r"([A-Z]{1,2}[0-9][A-Z0-9]?)\s*([0-9][A-Z]{2})", postcode.strip().upper())
    if not found:
        raise ValueError("is not a full UK postcode")
    return " ".join(found.groups())


class ProductRead(Read):
    sku: str
    slug: str
    name: str
    description: str
    unit_cents: int


class CardRead(Read):
    id: int
    brand: str
    last4: str
    expiry: str
    expired: bool


class QuoteLine(BaseModel):
    sku: str
    name: str
    quantity: int
    unit_cents: int

    @computed_field  # type: ignore[prop-decorator]
    @property
    def line_cents(self) -> int:
        return self.quantity * self.unit_cents


class AppliedDiscount(BaseModel):
    code: str
    percent: int
    cents: int


class Quote(BaseModel):
    lines: list[QuoteLine]
    subtotal_cents: int
    discount: AppliedDiscount | None
    tax_cents: int
    total_cents: int
    currency: str = "GBP"


class CartRead(BaseModel):
    id: int
    code: str | None
    # Why the code gives nothing at the moment, when it does not.
    code_refused: dict[str, Any] | None
    quote: Quote


class AddItem(BaseModel):
    sku: Word
    quantity: Annotated[int, Field(strict=True, ge=1, le=MOST_OF_ONE)]


class SetQuantity(BaseModel):
    quantity: Annotated[int, Field(strict=True, ge=0, le=MOST_OF_ONE)]


class UseCode(BaseModel):
    code: Annotated[str, StringConstraints(strip_whitespace=True, to_upper=True, min_length=1), AfterValidator(no_nul)]


class Delivery(Read):
    name: Annotated[Line, Field(max_length=100)]
    address: Annotated[Line, Field(max_length=200)]
    town: Annotated[Line, Field(max_length=100)]
    postcode: Annotated[str, AfterValidator(tidy_postcode)]


class Checkout(BaseModel):
    card: Id
    delivery: Delivery


class PaidWith(BaseModel):
    brand: str
    last4: str


class Email(BaseModel):
    to: str
    status: Receipt


class OrderSummary(Read):
    number: int
    placed_at: datetime
    total_cents: int


class OrderRead(Quote):
    number: int
    placed_at: datetime
    card: PaidWith
    delivery: Delivery
    email: Email


class Products(BaseModel):
    products: list[ProductRead]


class OneProduct(BaseModel):
    product: ProductRead


class Cards(BaseModel):
    cards: list[CardRead]


class OneCart(BaseModel):
    cart: CartRead


class Orders(BaseModel):
    orders: list[OrderSummary]


class OneOrder(BaseModel):
    order: OrderRead
