from contextlib import suppress

from django.shortcuts import redirect, render
from django.views.decorators.http import require_POST, require_safe

from .forms import CodeForm, problem_with
from .models import MOST_OF_ONE, TooMany
from .session import current_basket


def show(request, basket, form=None):
    """The page, or only what changes on it when htmx asked."""
    lines = basket.lines() if basket else []
    context = {"lines": lines, "most": MOST_OF_ONE}
    if lines:
        context |= {
            "basket": basket,
            "quote": basket.quote(),
            "problem": problem_with(basket.code, basket.subtotal()) if basket.code else None,
            "form": form or CodeForm(basket=basket),
        }
    return render(request, "basket/basket.html" + ("#contents" if request.htmx else ""), context)


def changed(request, basket):
    return show(request, basket) if request.htmx else redirect("basket:basket")


@require_safe
def basket(request):
    return show(request, current_basket(request))


@require_POST
def change_line(request, pk):
    basket = current_basket(request)
    change = request.POST.get("change")
    # A line another tab has removed is as this one wants it, or not worth a word.
    line = basket and basket.lines().filter(pk=pk).first()
    if line and change == "remove":
        line.delete()
    elif line:
        # The page offers no more than there may be.
        with suppress(TooMany):
            basket.add(line.product, 1 if change == "more" else -1)
    return changed(request, basket)


@require_POST
def apply_code(request):
    basket = current_basket(request)
    if not basket:
        return changed(request, basket)
    form = CodeForm(request.POST, basket=basket)
    if not form.is_valid():
        return show(request, basket, form)
    basket.code = form.cleaned_data["code"]
    basket.save(update_fields=["code"])
    return changed(request, basket)


@require_POST
def remove_code(request):
    basket = current_basket(request)
    if basket:
        basket.code = ""
        basket.save(update_fields=["code"])
    return changed(request, basket)
