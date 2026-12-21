INSERT INTO products (sku, name, unit_cents, position) VALUES
  ('BEANS-250', 'House blend beans, 250 g', 850, 1),
  ('MUG', 'Enamel mug', 1200, 2),
  ('FILTERS-100', 'Paper filters, pack of 100', 450, 3),
  ('GRINDER', 'Hand grinder', 3995, 4);

INSERT INTO discount_tiers (code, min_subtotal_cents, percent) VALUES
  ('WELCOME10', 0, 10),
  ('BULK', 5000, 5),
  ('BULK', 10000, 10);
