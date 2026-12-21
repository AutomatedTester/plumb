// The checkout's web client: add items, apply a discount code, choose a
// saved card, pay and see the confirmation. It talks to the cart service
// only, at /api on its own origin, and remembers its cart in localStorage.
//
// Everything a person sees has a role and an accessible name, so the suite
// finds it by meaning.

interface QuoteLine {
  sku: string;
  name: string;
  quantity: number;
  unit_cents: number;
  line_cents: number;
}

interface Quote {
  lines: QuoteLine[];
  subtotal_cents: number;
  discount: { code: string; percent: number; cents: number } | null;
  tax_cents: number;
  total_cents: number;
}

interface Refusal {
  error: string;
  [key: string]: unknown;
}

interface Cart {
  id: number;
  code: string | null;
  code_refused: Refusal | null;
  quote: Quote;
}

interface Product {
  sku: string;
  name: string;
  unit_cents: number;
}

interface Card {
  id: number;
  brand: string;
  last4: string;
  expiry: string;
  expired: boolean;
}

interface Order {
  number: number;
  total_cents: number;
  card: { brand: string; last4: string };
  email: { to: string; status: string };
}

const CART_KEY = "checkout.cart";

const state: {
  products: Product[];
  cards: Card[];
  cart: Cart | undefined;
  card: number | undefined;
  problem: string | undefined;
  order: Order | undefined;
} = { products: [], cards: [], cart: undefined, card: undefined, problem: undefined, order: undefined };

/** Pence as pounds, such as `£18.36`. */
function pounds(cents: number): string {
  return `£${Math.floor(cents / 100).toLocaleString("en-GB")}.${String(cents % 100).padStart(2, "0")}`;
}

class Refused extends Error {
  readonly status: number;
  readonly body: Refusal;
  constructor(status: number, body: Refusal) {
    super(body.error);
    this.status = status;
    this.body = body;
  }
}

async function api<T>(method: string, path: string, body?: unknown): Promise<T> {
  const init: RequestInit = { method };
  if (body !== undefined) {
    init.headers = { "content-type": "application/json" };
    init.body = JSON.stringify(body);
  }
  const response = await fetch(path, init);
  const json = (await response.json()) as T & Refusal;
  if (!response.ok) throw new Refused(response.status, json);
  return json;
}

/** What a person reads for a refusal. */
function explain(refusal: Refusal): string {
  switch (refusal.error) {
    case "unknown_code":
      return `${String(refusal["code"])} is not a discount code.`;
    case "code_needs_more":
      return `${String(refusal["code"])} needs a subtotal of ${pounds(Number(refusal["min_subtotal_cents"]))} or more.`;
    case "card_expired": {
      const card = refusal["card"] as { brand: string; last4: string; expiry: string };
      return `Your ${card.brand} ending ${card.last4} expired in ${card.expiry}. Choose another card.`;
    }
    case "cart_empty":
      return "Your cart is empty.";
    case "cart_closed":
      return "That cart has already been paid for, so this is a new one.";
    case "pricing_unavailable":
      return "Prices are unavailable just now. Try again in a moment.";
    default:
      return `Something went wrong (${refusal.error}).`;
  }
}

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  attrs: Record<string, string | boolean> = {},
  ...children: (Node | string | undefined)[]
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(attrs)) {
    if (value === false) continue;
    node.setAttribute(name, value === true ? "" : value);
  }
  for (const child of children) if (child !== undefined) node.append(child);
  return node;
}

function button(label: string, onClick: () => void, attrs: Record<string, string | boolean> = {}): HTMLButtonElement {
  const b = el("button", { type: "button", ...attrs }, label);
  b.addEventListener("click", onClick);
  return b;
}

/** Runs a change to the cart and shows the cart it returns, or why it was refused. */
async function change(run: () => Promise<{ cart: Cart }>): Promise<void> {
  try {
    state.cart = (await run()).cart;
    state.problem = undefined;
  } catch (error) {
    await refused(error);
  }
  render();
}

/** Shows why a request failed. A cart paid for elsewhere is replaced
 * with a new one. */
async function refused(error: unknown): Promise<void> {
  if (!(error instanceof Refused)) {
    state.problem = `The checkout could not reach the shop: ${error instanceof Error ? error.message : String(error)}`;
    return;
  }
  state.problem = explain(error.body);
  if (error.body.error === "cart_closed") {
    try {
      await newCart();
      state.card = undefined;
    } catch (again) {
      await refused(again);
    }
  }
}

async function newCart(): Promise<void> {
  const { cart } = await api<{ cart: Cart }>("POST", "/api/carts");
  localStorage.setItem(CART_KEY, String(cart.id));
  state.cart = cart;
}

function setQuantity(sku: string, quantity: number): Promise<void> {
  return change(() => api("PUT", `/api/carts/${state.cart!.id}/items/${encodeURIComponent(sku)}`, { quantity }));
}

function productsSection(): HTMLElement {
  // The quantity is read when the button is pressed, from the cart as the
  // last reply left it.
  const quantity = (sku: string) => state.cart?.quote.lines.find((l) => l.sku === sku)?.quantity ?? 0;
  return el(
    "section",
    { "aria-labelledby": "products-heading" },
    el("h2", { id: "products-heading" }, "Products"),
    el(
      "ul",
      { "aria-label": "Products" },
      ...state.products.map((p) =>
        el(
          "li",
          {},
          el("span", {}, `${p.name}, ${pounds(p.unit_cents)}`),
          button(`Add ${p.name}`, () => void setQuantity(p.sku, quantity(p.sku) + 1)),
        ),
      ),
    ),
  );
}

function cartSection(cart: Cart): HTMLElement {
  const { quote } = cart;
  const section = el("section", { "aria-labelledby": "cart-heading" }, el("h2", { id: "cart-heading" }, "Your cart"));
  if (quote.lines.length === 0) {
    section.append(el("p", {}, "Your cart is empty."));
    return section;
  }
  section.append(
    el(
      "ul",
      { "aria-label": "Cart" },
      ...quote.lines.map((l) =>
        el(
          "li",
          { "aria-label": `${l.quantity} × ${l.name}, ${pounds(l.line_cents)}` },
          el("span", {}, `${l.quantity} × ${l.name}`),
          el("span", {}, pounds(l.line_cents)),
          button(`Remove one ${l.name}`, () => void setQuantity(l.sku, l.quantity - 1)),
        ),
      ),
    ),
  );
  const totals: [string, string][] = [["Subtotal", pounds(quote.subtotal_cents)]];
  if (quote.discount) totals.push([`Discount ${quote.discount.code} (${quote.discount.percent}%)`, `−${pounds(quote.discount.cents)}`]);
  totals.push(["VAT", pounds(quote.tax_cents)], ["Total", pounds(quote.total_cents)]);
  section.append(
    el(
      "ul",
      { "aria-label": "Totals" },
      ...totals.map(([label, amount]) =>
        el("li", { "aria-label": `${label} ${amount}`, class: label === "Total" ? "total" : "" }, el("span", {}, label), el("span", {}, amount)),
      ),
    ),
  );
  return section;
}

function codeSection(cart: Cart): HTMLElement {
  const section = el("section", { "aria-labelledby": "code-heading" }, el("h2", { id: "code-heading" }, "Discount code"));
  if (cart.code !== null) {
    section.append(
      el("p", {}, cart.code_refused ? `${cart.code} is not applied: ${explain(cart.code_refused)}` : `${cart.code} applied.`),
      button(`Remove code ${cart.code}`, () => void change(() => api("DELETE", `/api/carts/${cart.id}/code`))),
    );
    return section;
  }
  const input = el("input", { id: "code", name: "code", autocomplete: "off" });
  const form = el(
    "form",
    { "aria-label": "Discount code" },
    el("label", { for: "code" }, "Discount code"),
    input,
    " ",
    el("button", { type: "submit" }, "Apply code"),
  );
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    void change(() => api("PUT", `/api/carts/${cart.id}/code`, { code: input.value }));
  });
  section.append(form);
  return section;
}

function paySection(cart: Cart): HTMLElement {
  const cards = el(
    "fieldset",
    {},
    el("legend", {}, "Pay with"),
    ...state.cards.map((c) => {
      const id = `card-${c.id}`;
      const radio = el("input", { type: "radio", name: "card", id, value: String(c.id), checked: state.card === c.id });
      radio.addEventListener("change", () => {
        state.card = c.id;
        render();
      });
      const label = `${c.brand} ending ${c.last4}, ${c.expired ? "expired" : "expires"} ${c.expiry}`;
      return el("label", { for: id }, radio, ` ${label}`);
    }),
  );
  const empty = cart.quote.lines.length === 0;
  const pay = button(`Pay ${pounds(cart.quote.total_cents)}`, () => void checkout(cart), {
    class: "primary",
    disabled: empty || state.card === undefined,
  });
  return el("section", { "aria-labelledby": "pay-heading" }, el("h2", { id: "pay-heading" }, "Payment"), cards, pay);
}

async function checkout(cart: Cart): Promise<void> {
  try {
    const { order } = await api<{ order: Order }>("POST", `/api/carts/${cart.id}/checkout`, { card: state.card });
    localStorage.removeItem(CART_KEY);
    state.order = order;
    state.problem = undefined;
  } catch (error) {
    await refused(error);
  }
  render();
}

function confirmation(order: Order): HTMLElement {
  return el(
    "section",
    { "aria-labelledby": "order-heading" },
    el("h2", { id: "order-heading" }, `Order ${order.number} confirmed`),
    el("p", {}, `You paid ${pounds(order.total_cents)} with your ${order.card.brand} ending ${order.card.last4}.`),
    el("p", {}, `A receipt is on its way to ${order.email.to}.`),
    button("Start a new order", () => void startOver()),
  );
}

async function startOver(): Promise<void> {
  state.order = undefined;
  state.card = undefined;
  await newCart();
  render();
}

function render(): void {
  const app = document.getElementById("app")!;
  const parts: (HTMLElement | undefined)[] = [el("h1", {}, "Checkout")];
  // An alert takes no name from its content, so it is named for what it says.
  if (state.problem) parts.push(el("p", { role: "alert", "aria-label": state.problem }, state.problem));
  if (state.order) parts.push(confirmation(state.order));
  else if (state.cart) parts.push(productsSection(), cartSection(state.cart), codeSection(state.cart), paySection(state.cart));
  app.replaceChildren(...parts.filter((p): p is HTMLElement => p !== undefined));
}

async function start(): Promise<void> {
  const [{ products }, { cards }] = await Promise.all([
    api<{ products: Product[] }>("GET", "/api/products"),
    api<{ cards: Card[] }>("GET", "/api/cards"),
  ]);
  state.products = products;
  state.cards = cards;
  const saved = localStorage.getItem(CART_KEY);
  if (saved) {
    try {
      state.cart = (await api<{ cart: Cart }>("GET", `/api/carts/${saved}`)).cart;
    } catch (error) {
      if (!(error instanceof Refused)) throw error;
    }
  }
  if (!state.cart) await newCart();
  render();
}

start().catch((error: unknown) => {
  state.problem = `The checkout could not start: ${error instanceof Error ? error.message : String(error)}`;
  render();
});
