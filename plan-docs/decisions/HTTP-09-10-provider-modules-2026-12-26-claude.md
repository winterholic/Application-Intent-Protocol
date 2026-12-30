# HTTP-09 payment and HTTP-10 mail/SMS/push modules (2026-12-26, claude)

Status: implemented as shippable Node and Python modules with local synthetic-provider proof. Real-provider proof remains open. Founder approved the recommended design of memo `http-job-communication-package-2026-12-26-claude.md` (HTTP-09, HTTP-10) on 2026-12-26.

## Problem
Apps that send notifications or take payments rebuild the same unsafe parts: where a message goes, what amount is charged, whether a callback may be believed, and what happens when a reply is lost. The platform already had named HTTP integrations, an effect journal, signed inbound webhooks and a settlement path (JOB-07), but no vetted composition and no authorization model for recipients and orders. PRINCIPLES gate: 3 (authorization explicit), 4, 7.

## Chosen design
Plain extension modules under `product/modules/` (`notify/`, `payment/`), copied into an app's worker directory and imported from its job extension (Python through `importlib.util.spec_from_file_location`, the documented pattern under `-P`). No new DSL, wire or fingerprint. The recursive digest (EXEC-09) pins them like app code.
- Ownership is the app's row policy. A caller names a contact row or an order row, never an address or an amount. The module reads the row with `ctx.data.read` under the job principal; a missing and a not-visible row produce one refusal. Notify additionally needs verified, opted-in and a template-allowed channel at execution time. Payment takes amount and currency from the row.
- State changes go through the app's own transitions: `markPaid` for a service principal only, `requestRefund` (the refund authorization, run before any provider call) and `markRefunded` for staff.
- Payment callbacks use the existing signed webhook trigger. The module treats the body as a hint naming a session, resolves the order by session under the webhook principal's policy, asks the provider (authenticated GET query integration) for the session state, compares amount and currency with the order and only then marks paid.
- Idempotency: one `ctx.http.call` per provider call with a stable effect key (`notify-<channel>-<hash>`, `pay-checkout-<order>`, `pay-refund-<order>`); the broker derives the provider `Idempotency-Key`. Cross-job duplicate suppression is the enqueue idempotency key (documented).
- A lost reply is `WIRE.EFFECT_UNKNOWN`, deliberately not caught; the operator settles through JOB-07 and redrives.
- Provider shapes are adapters. `mailpit` and `generic` (SMS, push) ship for verification; the payment module ships a neutral adapter for synthetic providers. No real provider adapter is shipped or claimed.
- Templates are a closed registry: declared variables, length bounds, no control characters in header values (subject).

## Alternatives
- A platform feature (new DSL construct `payment`/`notify`): needs a gate decision for each provider's semantics and fixes one shape forever. Rejected; modules keep the platform surface unchanged and are replaceable per app.
- Callers pass address/amount: rejected, it makes every caller a trust boundary.
- Trust a signed callback's payload as the paid fact: rejected, a valid signature authenticates the sender not the amount; the provider state query is the fact.
- Reject codes visible in job status: durable jobs only expose `WIRE.EXTENSION_REJECTED` to the caller (no `appCode`); adding one is a wire change outside this item, so exact codes are asserted by the module unit tests with a recording ctx.

## Compatibility
Additive and opt-in. Apps that do not copy the files are unaffected.

## Security
Row-policy dependence is tested by weakening it (`rows read when true` makes the foreign-contact test fail). Header injection, undeclared template variables, oversized variables, forged or unsigned callbacks, amount and currency mismatch, a customer marking her own order paid, and refund by a non-staff principal are refused with no provider traffic where applicable. Known limit: a second job for the same business event under a different enqueue key is a different run and gets a different provider key; apps use stable enqueue keys.

## Evidence
`plan-docs/backend-capability/http09-10-provider-modules-impl-2026-12-26-claude.md`.
