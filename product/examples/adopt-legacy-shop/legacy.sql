-- An existing application's tables, as a developer would already have them. AIP adopts them in place: no business DDL runs.
CREATE SCHEMA shop_legacy;
CREATE TABLE shop_legacy.customers (
  id bigint PRIMARY KEY,
  email text NOT NULL UNIQUE
);
CREATE TABLE shop_legacy.orders (
  id bigint PRIMARY KEY,
  customer_id bigint NOT NULL REFERENCES shop_legacy.customers (id),
  status text NOT NULL DEFAULT 'new',
  total_cents integer NOT NULL CHECK (total_cents >= 0)
);
INSERT INTO shop_legacy.customers VALUES (1, 'a@example.test'), (2, 'b@example.test');
INSERT INTO shop_legacy.orders VALUES (10, 1, 'new', 1200), (11, 2, 'paid', 500);
