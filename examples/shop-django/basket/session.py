"""The basket of a browser, whose session holds its id."""

from .models import Basket

KEY = "basket"


def latest_basket(request):
    """The basket the browser filled last, paid for or not."""
    if id := request.session.get(KEY):
        return Basket.objects.select_related("order").filter(pk=id).first()


def current_basket(request):
    """What the browser is buying. A basket ends when it is paid for."""
    basket = latest_basket(request)
    if basket and not hasattr(basket, "order"):
        return basket


def start_basket(request):
    """The browser's basket, or a new one."""
    basket = current_basket(request)
    if not basket:
        basket = Basket.objects.create()
        request.session[KEY] = str(basket.pk)
    return basket
