# HTTP-12 webhook compatibility and operations

Status: implemented 2026-12-27 (founder approved recommended designs as new public contracts). Author: Claude.

## Problem

Inbound webhooks accepted one configured secret per route and outbound deliveries were signed with one secret, so a secret rotation
meant either dropping deliveries or a flag day with every subscriber. There was no evidence against signatures made by other
implementations, no operator counters for accepted/rejected deliveries or delivery outcomes, and the race between deactivating a
subscriber and a fan-out already in progress was undocumented and untested.

## Chosen design

- Inbound keyring: `webhooks[].previous_secret_envs` (max 2). The verifier tries the current secret, then retired ones, per scheme
  (generic HMAC, Stripe, Standard Webhooks). The delivery identity does not depend on the secret, so dedupe across a rotation holds.
  A missing or malformed retired variable fails startup; validation requires 16+ bytes and distinct keys. No implicit expiry:
  retiring means deleting the entry.
- Outbound dual signature: `outbound_webhooks[].previous_signing_secret_envs` (max 2). Every delivery carries one `v1,` signature per
  key, newest first, space separated (Standard Webhooks multi-signature). The sender fingerprint includes retired keys only when
  present, so existing deployments keep their fingerprint.
- Counters on `/metrics`: `aip_webhook_inbound_total{webhook,outcome}` (including `secret_current`/`secret_previous`) and
  `aip_webhook_outbound_total{outcome}` (`delivered`/`failed`/`unknown`), counted in one shared place for both relational adapters.
  Labels are operator-defined names and fixed outcomes only.
- Interoperability: published vectors (GitHub docs, Standard Webhooks reference data) plus signatures produced by Node `crypto` and
  Python `hmac` against the live HTTP route.
- Subscription removal: no platform-enforced send-time check (policy is app-owned). The documented patterns are `fanoutListed`
  (accepts one send after a concurrent deactivation) and `fanoutChecked` (re-reads the row right before sending). Both are proven.

## Alternatives rejected

Time-boxed automatic expiry of retired secrets (silent rejection of valid deliveries, clock dependence); a single list-valued
`secret_env` (breaks the one-variable-per-secret rule and hides which secret is current); per-destination metric labels (unbounded
cardinality, leaks subscriber URLs); a platform lock that blocks sends to a subscriber being deactivated (cannot cover an already
in-flight HTTP request and would couple delivery to app data semantics).

## Compatibility

All new config keys are optional and default empty. Existing facts, fingerprints and job keys are unchanged. The `Webhook` and
`WebhookSenderConfig` Rust structs gained a field (test literals updated).

## Security

Fail closed on config typos; constant-time MAC comparison retained for every key; metrics never contain URLs, ids, bodies or secrets;
a retired secret can only authenticate, never change the delivery identity. Residual: replay of generic HMAC (no timestamp) is
unchanged and documented.
