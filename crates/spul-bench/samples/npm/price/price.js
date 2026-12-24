export const EDITION = 0;

/** The price in cents of `quantity` at `cents` each, a tenth off from ten. */
export function price(quantity, cents) {
  const full = quantity * cents;
  return quantity >= 10 ? full - Math.round(full / 10) : full;
}
