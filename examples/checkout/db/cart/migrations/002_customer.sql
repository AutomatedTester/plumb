-- The checkout has one customer, with three saved cards: two that work and
-- one that expired in November 2025.
INSERT INTO customers (id, name, email) VALUES (1, 'Sam Taylor', 'sam@example.com');

INSERT INTO cards (id, customer_id, brand, last4, expiry_month, expiry_year) VALUES
  (1, 1, 'Visa', '4242', 12, 2030),
  (2, 1, 'Mastercard', '4444', 8, 2028),
  (3, 1, 'Visa', '0005', 11, 2025);
