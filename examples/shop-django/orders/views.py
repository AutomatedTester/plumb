from django.contrib import messages
from django.shortcuts import get_object_or_404, redirect, render
from django.views.decorators.http import require_http_methods, require_safe

from basket.session import current_basket, latest_basket

from .checkout import CardExpired, NothingToBuy, place_order
from .forms import CheckoutForm


@require_http_methods(["GET", "HEAD", "POST"])
def checkout(request):
    # Pay may be pressed twice: the second time the basket is paid for, and
    # has its order.
    basket = latest_basket(request) if request.method == "POST" else current_basket(request)
    if not basket or not basket.count():
        return redirect("basket:basket")
    form = CheckoutForm(request.POST if request.method == "POST" else None, customer=request.customer)
    if form.is_valid():
        delivery = form.cleaned_data
        card = delivery.pop("card")
        try:
            order = place_order(basket, request.customer, card, delivery)
        except CardExpired:
            form.add_error(None, f"Your {card} expired in {card.expiry}. Choose another card.")
        except NothingToBuy:
            return redirect("basket:basket")
        else:
            messages.success(request, "Thank you. Your order is confirmed.")
            return redirect(order)
    context = {"form": form, "lines": basket.lines(), "quote": basket.quote()}
    return render(request, "orders/checkout.html", context)


@require_safe
def orders(request):
    return render(request, "orders/orders.html", {"orders": request.customer.orders.all()})


@require_safe
def order(request, number):
    order = get_object_or_404(request.customer.orders, pk=number)
    return render(request, "orders/order.html", {"order": order, "items": order.items.all()})
