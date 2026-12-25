from django.contrib import messages
from django.shortcuts import get_object_or_404, redirect, render
from django.views.decorators.http import require_http_methods, require_safe

from basket import session
from basket.models import MOST_OF_ONE, TooMany

from .forms import AddToBasketForm
from .models import Product


@require_safe
def catalogue(request):
    words = request.GET.get("q", "").strip()
    return render(request, "catalogue/catalogue.html", {"words": words, "products": Product.objects.search(words)})


@require_http_methods(["GET", "HEAD", "POST"])
def product(request, slug):
    product = get_object_or_404(Product, slug=slug)
    form = AddToBasketForm(request.POST if request.method == "POST" else None)
    if form.is_valid():
        quantity = form.cleaned_data["quantity"]
        try:
            session.start_basket(request).add(product, quantity)
        except TooMany:
            form.add_error("quantity", f"A basket holds {MOST_OF_ONE} of each product, and that would be more.")
        else:
            messages.success(request, f"Added {quantity} × {product.name} to your basket.")
            return redirect(product)
    return render(request, "catalogue/product.html", {"product": product, "form": form})
