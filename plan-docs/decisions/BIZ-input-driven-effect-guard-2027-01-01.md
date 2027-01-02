# BIZ-01 input-driven conditional effect: DECIDED 2027-01-02 (effect half implemented)

**[FOUNDER] 2027-01-02, Q2 "full widening":** `when` is allowed on every transition effect kind (create, update, delete, notify), and the
transition's *declared* `input` may be read in it. The historical refusal recorded below is replaced deliberately. What stays: an undeclared
`input.x` is `DEF.UNKNOWN_FIELD`; comparing a caller `input` with a field that has a read policy stays `DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION`;
the guard is evaluated on the pre-transition state (match/value timing of effects is unchanged and the match-state decision below is not
touched); a false guard skips only that effect; `allow`, budgets, limits and rollback are unchanged; the facts `when` key exists only when
written, so existing definitions keep identical facts, digests and generated output. Workflow step `when` is CL-WP6.
Source: `engine/aip-definition/src/branch_effect.rs`, `engine/aip-write/src/effect_guard.rs`; native proof
`crates/aip-cli/tests/pg_effect_guard_http.rs`. Tests replaced: `conditional_effect_input_diagnostic_tests` (sema.rs) by the
`branch_effect::tests` module, and the `expr_arith.rs` input-in-when assertion.

The text below is the pre-decision record, kept for history.

---

# BIZ-01 input-driven conditional effect: decision pending

**BLOCKED_DECISION — established definition scope.** No new accepted syntax,
policy, authority, default, or runtime behavior is authorized by this record.

BIZ-01 seeks useful typed conditions and intermediate results without forcing
application extensions. The current ordinary DSL permits a declared numeric
transition input in `from`/`allow`, arithmetic, and supported direct internal
create values. It does not permit it in a conditional update effect's
`when`. Actual ordinary check rejects a declared input in that guard with
DEF.UNKNOWN_FIELD while valid from/allow/effect arithmetic works in both ID
wire modes. See [actual baseline](../1.0-product-standard/evidence/BIZ-input-driven-effect-guard-2027-01-01.md).

The current definition-syntax input contract describes comparisons in
from/allow only. The diagnostic prose mentions a restriction involving effect
when and input, but that is not acceptance of this feature. The existing
historical test `spikes/spike-v1-fixture/tests/expr_arith.rs`
`b2_from_and_effect_when_keep_refusing_the_same_mix` explicitly records
that caller input is outside an effect guard's scope. The compiler retains
that scope restriction. Do not treat diagnostic prose as permission to
widen it.

Product-level options:

- Keep the current scope, clarify the diagnostic, and document the
  capability gap. Applications needing the ordinary branch may declare
  distinct supported transitions, but that is not full first-party conditional
  expression coverage.
- Deliberately design a future typed conditional input feature, including
  compatibility, existing authority boundaries, declarative semantics for
  pre/post-state matching, and verified adapter parity before implementation.
  Approval for that capability and its contract is separate from this
  baseline.

Existing rejection semantics and code should remain until a deliberate
contract decision. This item is not completion of BIZ-01.
