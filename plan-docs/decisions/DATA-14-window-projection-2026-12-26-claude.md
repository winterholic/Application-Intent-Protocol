# DATA-14 window projections: decision record (2026-12-26)

Status: decided by delegation of the founder, implemented in the same change set.

## Problem

Repeated reporting needs (rank within a group, running totals, moving averages) cannot be expressed by the
existing grouped `report` (global top-N over group keys) or by `aggregate`. Exposing raw SQL, a caller-chosen
`OVER (...)` clause, or CTEs is forbidden by docs/PRINCIPLES.md (no unbounded SQL exposure, row policy first).

## Chosen design (option B of the 2026-12-11 note)

Server-declared, bounded window projections, one more opt-in read path in `expose read`.

Definition syntax, identical in `.aip`, `.e.ts`/`.e.py` (embedded text) and `.h.ts`/`.h.py` (data literal, one
string per window using the same parser):

    window <name> = rowNumber|rank|denseRank|sum <field>|avg <field>
                    [partition a, b] order f [asc|desc], ... [rows N preceding | rows unbounded preceding]
    budget { ...; windowRows N }

Compiler rules (no new DEF codes; reuses DEF.UNSUPPORTED/DUPLICATE/MISSING_ITEM/BAD_BUDGET/BAD_LIMIT):
at most 8 windows, 4 partition keys, 4 order keys; `order` required; sum/avg need an explicit frame; ranking
functions reject a frame; frame length 1..1000; `windowRows` 1..100000, required whenever a window exists and
below the read cost budget; all referenced fields must be exposed, unguarded (no field read policy) and
unencrypted; partition types Int/Bool/Text/Date/Enum, order types Int/Decimal/Bool/Text/Date/Time/Enum
(Enum excluded from ordering because the engines order enums differently); value field Int or Decimal with
precision <= 33 so sums cannot overflow Decimal(38).

Facts: `exposeRead.windows.<name> = {fn, field, partition, order:[{field,desc}], frame}` and
`exposeRead.budget.windowRows`. Definitions without windows produce byte-identical facts and digests
(regression test).

Wire: `/read` with `{read, window:[names], select, partition:{field:value}, rankAtMost:{name:n}, limit}`.
The caller picks declared names only. It cannot send partition, order, frame or expressions. No filter, cursor
or offset (the population is fixed by definition plus row policy). `partition` equality is allowed only on keys
that are partition keys of every requested window, so a narrowing never changes any other partition's result.
`rankAtMost` only on requested ranking windows (1..1000).

Semantics:
- Row policy and the partition narrowing run before the window computation (hidden rows cannot change a rank,
  sum or average; oracle test with hidden decoys).
- Input is bounded by `windowRows`. The planner reads at most `windowRows + 1` input rows and a fail-closed
  probe raises when the bound is exceeded: `WIRE.WINDOW_INPUT_EXCEEDED` (SQLSTATE 2201E on PostgreSQL via a
  lazily evaluated `ln(0)`, errno 3141 on MySQL via an invalid JSON cast). Partial windows are never returned.
- Deterministic ties: rank/denseRank keep ties; rowNumber/sum/avg append `id` as the last order key. NULL
  ordering is the PostgreSQL default (NULLS LAST asc, FIRST desc) and is emulated on MySQL.
- sum -> `Decimal<38,scale>`; avg -> `Decimal<38,scale+4>`, rounded half away from zero in both dialects;
  ranking outputs are `Int`; sum/avg are nullable exactly when the source field is.
- Cost: `limit * (1 + select + windows) + windowRows` must fit the declared cost budget (`WIRE.COST_EXCEEDED`).

SDK: TS `client.window(resource, options)` with `WindowOptions/WindowRow` types, Python `window_<resource>()`,
descriptors in the generated binding, exact-key response validation. The window definition (partition, order,
frame) is part of the contract fingerprint, because it changes what a caller receives.

## Alternatives rejected

- Arbitrary SQL, caller-supplied `OVER` clauses or CTEs: unbounded and unauditable.
- Extra window columns on the normal read planner: filter/cursor/offset would change the window population.
- Postprocessing of a complete small report (option A): cannot handle truncated or unbounded history.
- Silent truncation of the input at `windowRows`: yields wrong ranks without any signal; rejected for fail-closed.

## Compatibility and security

Purely additive: new optional keys, a new wire code (`WIRE.WINDOW_INPUT_EXCEEDED`, Li, Never retry), a new
contract section only for resources that declare windows. Authorization is the existing row policy; field-level
read policies on a window field are refused at compile time rather than approximated. All caller values are
bound parameters (injection test). Both dialects are covered by result oracles (see the evidence file).
