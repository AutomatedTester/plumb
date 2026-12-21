-- The pricing service's catalogue: what each product costs, and the
-- discount codes with their tiers. Prices are in pence, before VAT.
CREATE TABLE products (
  sku text PRIMARY KEY,
  name text NOT NULL UNIQUE,
  unit_cents integer NOT NULL CHECK (unit_cents > 0),
  position integer NOT NULL UNIQUE
);

-- A code can have several tiers: the one with the highest minimum the
-- subtotal reaches applies.
CREATE TABLE discount_tiers (
  code text NOT NULL,
  min_subtotal_cents integer NOT NULL CHECK (min_subtotal_cents >= 0),
  percent integer NOT NULL CHECK (percent BETWEEN 1 AND 100),
  PRIMARY KEY (code, min_subtotal_cents)
);
