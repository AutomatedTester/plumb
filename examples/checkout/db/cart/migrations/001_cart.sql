-- The cart service's database: the customer and their saved cards, carts,
-- orders, the job queue and the emails it sent. Times are written by the
-- service from its own clock, never by Postgres's now(), so a test's
-- virtual clock decides them.
CREATE TABLE customers (
  id integer PRIMARY KEY,
  name text NOT NULL,
  email text NOT NULL
);

CREATE TABLE cards (
  id integer PRIMARY KEY,
  customer_id integer NOT NULL REFERENCES customers,
  brand text NOT NULL,
  last4 text NOT NULL CHECK (last4 ~ '^[0-9]{4}$'),
  expiry_month integer NOT NULL CHECK (expiry_month BETWEEN 1 AND 12),
  expiry_year integer NOT NULL
);

CREATE TABLE carts (
  id bigserial PRIMARY KEY,
  customer_id integer NOT NULL REFERENCES customers,
  code text,
  created_at timestamptz NOT NULL
);

CREATE TABLE cart_items (
  cart_id bigint NOT NULL REFERENCES carts ON DELETE CASCADE,
  sku text NOT NULL,
  quantity integer NOT NULL CHECK (quantity BETWEEN 1 AND 99),
  -- Lines keep the order they were first added in.
  position integer NOT NULL,
  PRIMARY KEY (cart_id, sku)
);

-- An order's number is its id; numbers start at 1001.
CREATE TABLE orders (
  id bigint GENERATED ALWAYS AS IDENTITY (START WITH 1001) PRIMARY KEY,
  cart_id bigint NOT NULL UNIQUE REFERENCES carts,
  card_id integer NOT NULL REFERENCES cards,
  quote jsonb NOT NULL,
  total_cents integer NOT NULL,
  placed_at timestamptz NOT NULL
);

CREATE TABLE jobs (
  id bigserial PRIMARY KEY,
  kind text NOT NULL,
  payload jsonb NOT NULL,
  status text NOT NULL DEFAULT 'queued' CHECK (status IN ('queued', 'running', 'done', 'failed')),
  attempts integer NOT NULL DEFAULT 0,
  last_error text,
  created_at timestamptz NOT NULL,
  updated_at timestamptz NOT NULL
);
CREATE INDEX jobs_queued ON jobs (id) WHERE status = 'queued';

CREATE TABLE emails (
  id bigserial PRIMARY KEY,
  order_id bigint NOT NULL UNIQUE REFERENCES orders,
  recipient text NOT NULL,
  subject text NOT NULL,
  body text NOT NULL,
  sent_at timestamptz NOT NULL
);

-- An order's receipt is one job; this finds it.
CREATE INDEX jobs_order ON jobs ((payload ->> 'order')) WHERE kind = 'order-email';
