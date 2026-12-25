from typing import Annotated

from fastapi import APIRouter, Depends
from sqlmodel import col, select

from app.db import SessionDep
from app.models import Card, Customer
from app.schemas import CardRead, Cards

router = APIRouter(tags=["customers"])


def current_customer(session: SessionDep) -> Customer:
    """The shop has one, who is always signed in."""
    return session.exec(select(Customer).order_by(col(Customer.id)).limit(1)).one()


CustomerDep = Annotated[Customer, Depends(current_customer)]


@router.get("/cards")
def cards(session: SessionDep, customer: CustomerDep) -> Cards:
    found = session.exec(select(Card).where(Card.customer_id == customer.id).order_by(col(Card.id)))
    return Cards(cards=[CardRead.model_validate(card) for card in found])
