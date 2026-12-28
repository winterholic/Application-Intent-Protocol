# SEC-01 public count visibility: fail-closed default, explicit `release count public`

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

2026-12-26. Authority: founder approval of the recommended designs of the 2026-12-26 decision memos, with instruction to decide the remaining choices without asking. Status of SEC-01 in the ledgers is not changed by this file (the orchestrator updates the ledgers from the evidence file).

## Problem

`release count` did not apply the source `rows read`, while `sum`, `min`, `max`, `avg`, `countDistinct` and `sumProduct` did. A count was therefore a silent disclosure of rows the caller cannot read: adding a hidden row changed the value, and with `callerFilter read` or a `where` that reads the caller's `input` a caller could probe hidden field values one value at a time. 1.0 left the response values alone and only warned (`DEF.ADVISORY_PUBLIC_COUNT`, `DEF.ADVISORY_PUBLIC_COUNT_INPUT`) and rejected one oracle (`DEF.CALLER_FILTER_POLICY_REQUIRED`). Acceptance: hidden-row inference and caller-filter counterexamples; changing the public meaning needs approval (given).

## Design gate (docs/PRINCIPLES.md section 4)

1. Principle 2 (the server decides the execution authority) and 4 (explicit, machine-checkable declarations). Tension: principle 1 (less backend work) for apps that relied on a public count; they add one word.
2. Caller expressiveness: unchanged (the request wire is the same).
3. Developer burden: one keyword for a deliberately public count; nothing for ordinary counts.
4. Server authority: the server applies `rows read` by default; the caller can no longer choose to include hidden rows in any way.
5. JS/TS/Python: all five authoring forms carry the same fact (below).
6. One way to say each intent: visible count = `release count`; public count = `release count public`. No third spelling.
7. No means treated as an end.
8. The Open decision (SEC-01 public count) is the one decided here, with founder approval.

## Chosen design

- `release count` (default) applies the source `rows read` as a filter, the same SQL shape as the other measures: `count(*) FILTER (WHERE visible)` on PostgreSQL, `COUNT(CASE WHEN visible THEN 1 END)` on MySQL. This holds for per-row aggregates (`groupKey`) and standalone aggregates, with `callerFilter none` or `read`.
- `release count public` is the explicit opt-in to the old behavior. Syntax: DSL `release count public`; TS/Python embedded DSL identical; host object forms `release: "count public"`. All five forms produce identical facts (test `count_public_is_the_same_fact_in_every_authoring_form`).
- Facts: a public count adds `"countScope": "public"`; a default count's facts are byte-identical to before, so existing execution digests, contract fingerprints and SDK types do not change. The planner reads `countScope`; absence means visible-only.
- Diagnostics:
  - `DEF.ADVISORY_PUBLIC_COUNT` / `_INPUT` / `DEF.ADVISORY_TENANT_UNSCOPED_COUNT` now apply only to explicit public counts (the developer sees every deliberate disclosure in `aip service check`).
  - `DEF.CALLER_FILTER_POLICY_REQUIRED` (error) applies to public counts and the other measures with `callerFilter read`; a default count filters by `rows read` itself.
  - New `DEF.ADVISORY_COUNT_SOURCE_UNREADABLE`: a default count over a source without `rows read` is always 0 (deny-by-default). The message names the fix (`rows read` or `release count public`).

## Alternatives rejected

- Keep the asymmetry (A/B only): leaves the disclosure as a silent default, which contradicts the founder's fail-closed instruction.
- Make an undeclared count an error (`DEF.COUNT_PUBLIC_REQUIRED`): breaks every existing definition and concurrent work at check time, although the new default is already safe; the one-keyword migration is documented instead.
- A `visible` keyword (`release count visible`): two spellings for the default intent.
- Version flag per definition: more surface than the problem needs; the digest-stable facts make a flag unnecessary.

## Compatibility

Breaking for response values only where a where-less (or non-policy-implying) count crossed hidden rows. A definition whose `where` already implies the source policy returns the same value. Repository fixtures were migrated (historical application evidence (retired; not current proof), recruitment fixtures, aip-cli service_flow public-count matrix). `verification/1.0-consumers` apps are pinned consumer evidence of the 1.0 draft and are not migrated. Documented in CHANGELOG, COMPATIBILITY, product/SDK.md and product/SUPPORT.md; the generated spec files were regenerated from the registry.

## Security notes

Residual: a public count is still a disclosure by declaration; `DEF.ADVISORY_PUBLIC_COUNT*` and the tenant advisory keep it visible. `callerFilter read` on a public count remains an error unless `where` implies the policy. Field-hidden values are never usable in filters or `where` against caller input (unchanged diagnostics).
