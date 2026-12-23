EDITION = 0


def price(quantity: int, cents: int) -> int:
    """The price in cents of `quantity` at `cents` each, a tenth off from ten."""
    full = quantity * cents
    return full - round(full / 10) if quantity >= 10 else full
