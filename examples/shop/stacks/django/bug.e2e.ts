// @live spul-daemon: a real Spul daemon runs the Django shop with a bug in it and drives it in a browser.
import { pricingBug } from "../../suite/pricing-bug.ts";

// The lowest tier that the subtotal reaches, and not the best.
pricingBug(
  { package: "@spul/shop-django", url: "http://shop-django/" },
  {
    file: "examples/shop-django/basket/models.py",
    was: "filter(minimum__lte=subtotal).last()",
    now: "filter(minimum__lte=subtotal).first()",
  },
  /because .*query SELECT .*FROM "basket_discount"/,
);
