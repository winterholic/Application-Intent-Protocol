# Public S02 native supply-order example — exploratory implementation

Independent application of the public fictional garden-supply order requirements, not an official benchmark attempt. Public registry, reference, comparator, denominator, sealed custody and independent reviewer authority remain unchanged. There is no real money, payment, delivery, external provider, gateway, Worker or new trust path. The fixture operator's explicit confirm/decline commands are a deterministic simulated business outcome, **not observed provider exchange**.

## Three actual-ready native revisions

- Initial: bounded two-line order, server copies catalogue price and computes each line total, then applies both stock effects in the same atomic bundle/compose transaction. Same-SKU lines use two explicit effects against the same stock row; either failure must roll back the order and both effects. Confirm and decline are distinct guarded transaction commands moving reserved stock to committed or available.
- Change1: exact 10% per-line tier at quantity >=5, rounded half-up in integer cents. Server guard chooses one of four named quantity combinations; the caller supplies only the matching named stages, never the computed discount or price. Since existing arithmetic starts from a stored target and requires positive own-field terms, two bounded positive intermediate deduction fields carry the rounding steps; only final per-line discounts and prices are exposed. Placeholder values are explicitly checked in the create policy and actual catalogue price is copied by the server. For a noneligible line the internal deduction scratch is unused by the price command; its public discount remains zero. This is meaningful product friction, not an ideal general pricing DSL.
- Change2: at most one preterminal line cancellation, exact stock release, immutable quote plus active-line flag. Confirmation or decline applies only to remaining active lines. No hidden external application logic owns inventory or provider state.

The existing request builder assembles a single atomic creation+compose request with phase-specific named steps; it does not calculate prices, discounts, stock values or choose authorization. These paths are deliberately counted as **application code**, not generated code. Existing declared semantics make placement stages parameterless compose-only transitions: there is no independent expose apply for them. A bare create object is not a supported root /apply wire shape (WIRE.UNKNOWN_KEY). The separate committed-state check runs at transaction commit, so admitted create-only atomic bundles and truncated compositions must fail with WIRE.CHECK_FAILED. A committed order cannot restart placement because its state is no longer draft. Confirmation/decline/cancellation remain their explicit public business commands. This is not a general named server workflow or automatic branch selection; the caller still names the permitted stages and their order, and the declared guards plus final check enforce the final state. No actual in-place migration or concurrent commit-order stress is claimed. Logical ASCII order/line codes are business keys separate from AIP generated wire identities; same-key replay returns a settled receipt rather than a current-view response. Read snapshots represent line state/remaining quantity and quotes separately from the public reference's precise transformed response body. Exact aggregate order totals and external response projection are not implemented as an application endpoint.

## Native execution pending

From repository root with the documented isolated disposable DB guard, exact current linked CLI, pinned toolchain and selected installed SDK:

```sh
AIP_BIN=/path/to/verified/aip node --test product/tests/manual/public-s02-supply-order-native.test.mjs
```

Six planned native cases (3 revisions × decimal/safe ID wires), actual generated SDK requests, independent SQL stock balances, same-key replay and all business state checks. Includes unsupported bare create (exact UNKNOWN_KEY) and admitted create-only/truncated bundles (exact CHECK_FAILED), every placement stage denied by direct apply on a real row (exact NOT_EXPOSED), public catalog separation, committed placement restart refusal, failure on combined demand across same and distinct SKU, server-validated incorrect quote seed and wrong tier, quantity 4 versus 5, half-up ties, exact return of cancelled or declined reservation, later confirm, failed second cancel and terminal conflict, and generated Python read comparison. The shared fixture creates fresh owned schema/JWKS, binds two synthetic actors, seeds only immutable catalogue/initial stock and starts real AIP; application writes occur through SDK/native HTTP. Source-only **NOT_RUN**.

## Existing composition boundary

The product's existing `expose compose` declaration explicitly allows ordinary parameterless transitions without separately exposing them as apply. It does **not** make an `internal` transition public; those remain rejected. The existing `check name when ...` final changed-row transaction check is the second necessary boundary. Removing the redundant per-stage apply declarations and adding one committed-state check reduced the three source snapshots from 63→85→100 to 61→73→88 lines, while adding executable refusal assertions. No framework grammar, runtime, authority or public feature version changed. See [existing SDK bundle and compose contract](../../SDK.md), [DD-02 W-I5](../../../plan-docs/decisions/DD-02-write-scope.md) and the implementation in engine/aip-write/src/lib.rs (compose_plan_with_created, compose_exec, run_checks).

## Authored nonblank lines (actual source, not performance measurement)

| Revision | AIP declarations | Application request glue | App-specific configuration | Extension | Gateway | Migration | Operations |
|---|---:|---:|---:|---:|---:|---:|---:|
| initial | 61 | 7 | 0 | 0 | 0 | 0 | 0 |
| change1 | 73 | 9 | 0 | 0 | 0 | 0 | 0 |
| change2 | 88 | 9 | 0 | 0 | 0 | 0 |

Initial→change1 adds 12 declaration and 2 application lines; change2 adds 15 net declaration lines (existing effect lines also change) and no net request-glue lines (one existing placeholder line changes). This is not a claim that amendment effort equals net growth. Retain exact diff and independent inventory if assessed. New native scenario 134 nonblank test lines. Standard runtime fixture config and principal/catalogue setup are supplied by the shared test harness, not an app-specific configuration claim; actual generated/install artifacts, execution time/token/repair effort and comparator costs are unmeasured. Inventory classification is shared outside individual isolated application snapshots:

```sh
for p in initial change1 change2; do
 python3 tools/benchmark_kit/measure.py inventory "product/examples/public-s02-supply-order/$p" product/examples/public-s02-supply-order/classifications.json
done
```

## Registered public IDs — all unscored / NOT_RUN

- `S02.initial.native.01`: atomic reserve, direct synthetic terminal outcome and stock/line money observations source implemented; no provider integration, exact public current-view replay or aggregate order response.
- `S02.change1.native.01`: bounded declarative per-line quantity/rounding source implemented, actual native proof pending; limited arithmetic/conditional composition requires extra states and request glue.
- `S02.change2.native.01`: source implements guarded one-line cancellation and active-only later finalization, actual proof pending; immutable per-line quotes, no exact aggregate response projection.
- All integration IDs (`S02.initial.integration.01`, `S02.change1.integration.01`, `S02.change2.integration.01`) **blocked exact external HTTP contract**. No gateway proposed as a workaround. No normalization from independent expected trace into a claimed passing actual observation.

Use the actual outcome to prioritize a simpler native reusable arithmetic expression/conditional composition design and generated observation contract, not to claim a benchmark reduction, sealed reference correctness or release readiness.
