# Independent benchmark accounting kit (BENCH-01 / BENCH-02 preparation)

This is an additive **measurement and preregistration tool**, not a benchmark
result or an approval. It implements the fixed denominator and source-accounting
rules in [05-VALIDATION-STANDARD §3–6](../../plan-docs/1.0-product-standard/05-VALIDATION-STANDARD.md)
and follows the [release gate](../../plan-docs/1.0-product-standard/06-RELEASE-GATE.md).
No canonical checklist status changes here. BENCH-01 still needs an independent
reference implementation, sealed held-out requirements/tests, oracle mutation
verification and reviewer approval. BENCH-02 still needs independent actual
installation / native / integration executions and evidence. G6 stays UNVERIFIED.

## Public requirements versus held-out implementation

`domain_registry.json` contains **10** independently authored neutral domain
briefs S01–S10, each with an initial requirement and two successive changes. Each
phase has separate native and integration observable outcomes (60 public
assertion IDs). The labels are public acceptance envelope IDs, not secret tests,
answer fixtures, real HTTP endpoints or evidence of existing AIP support.

- Native: same application meaning, AIP wire permitted. Comparison framework
  need not implement AIP wire.
- Integration: independently specified HTTP contract shared by each compared
  implementation. External request/response shape is part of the requirement;
  gateway LOC must be counted rather than hidden.
- Publish the requirements/expected outcomes and environmental conditions to all
  implementers. Separate reviewer must create the actual reference oracle and
  hidden test inputs, verify them with good and ordinary deliberately incorrect
  reference implementations, and seal their content hash before implementation.
  Keep private holdout inputs/results away from implementers. Do not mistake this
  public registry for that holdout. Do not embed personal or ported project code.
- For provider-dependent rows document real provider versus deterministic fixture
  provider, as well as exact versions. This kit does not assert any real
  provider result. Product safety and stability gates remain separate.

## Use

Python 3.9+ standard library only, run from repository root:

```sh
python3 -m unittest discover -s tools/benchmark_kit -v

python3 tools/benchmark_kit/measure.py inventory \
  tools/benchmark_kit/examples/accounting_source \
  tools/benchmark_kit/examples/classifications.json > /tmp/accounting-inventory.json

python3 tools/benchmark_kit/measure.py digest tools/benchmark_kit/examples/preregistration.json
python3 tools/benchmark_kit/measure.py report \
  tools/benchmark_kit/domain_registry.json \
  tools/benchmark_kit/examples/preregistration.json \
  tools/benchmark_kit/examples/attempts.json \
  --plan-sha256 5bcc9850262eee0614a89299e75c037ac1a5dac9c6dc487449074a7a3e930fb7
```

The example is a **synthetic accounting control**, not an actual experiment:
8 preregistered slots, 3 supplied rows (one synthetic PASS, one TIMEOUT, one
SKIP), 5 missing slots retained as NOT_RUN. Each observed passing slot has
three assertion IDs. The direct LOC control fixture has 14 nonblank lines over
seven distinct direct categories, and each of the four separate other
categories contains two lines. No AI/model/provider/product ran.

## Preregistering a real measurement

1. Independently agree on public requirements, sealed private holdout, exact
   versioned assertions, fixture amounts, matching environments, tools,
   time/token budget, comparison framework installation and allowed dependencies.
2. Choose the domain/mode cells, framework identifiers, model families, trial
   count and goals explicitly. Each cell is multiplied by every framework,
   model family and repetition. Main experiments require exactly one candidate
   framework and at least one distinct comparator product, at least two model
   families and three repetitions, an approval reference and a hidden holdout
   digest. `framework_specs` pins role/product/version/lock digest; `model_specs`
   pins exact model/version/configuration digest; each cell selects a
   `provider_profile` of none, deterministic fixture or actual provider with
   pinned provider/version/configuration digest. Configuration digests refer
   to reviewed non-secret configuration artifacts. Explicit unique
   `attempt_ids` must match every expanded slot and each observation; changes
   require a new plan, not editing the old one.
3. Proposed goals in the synthetic sample reproduce the existing **proposal**:
   70% LOC reduction, 50% token and first-development-time reduction, 70%
   change effort reduction, 85% ordinary UX0–UX3 coverage, all required
   assertions passing. They are not approved goals or measured results.
4. Use canonical SHA-256 digest of JSON (UTF-8, sorted keys, compact separators)
   to pin registry and plan. Record those digests externally **before** observed
   results. Pass that already-recorded digest to report; deriving it from a
   modified plan after measurement defeats the independent seal.
5. Use distinct independent sessions and fixed resource budgets. Track actual
   installed version/lock, exact source revision, environment, product
   installation and run receipts, and raw output/measurement artifacts. A
   passing real attempt or passing assertion from a partial failed attempt needs
   installation and exact source provenance plus `observed_identity` matching
   the pinned framework, model and provider identities. A failed version
   mismatch with no passing assertions stays in the denominator and retains
   the mismatched observed identity. Absent identity requires a reason;
   the report retains attempt identifier, planned and observed identities,
   match state, source/install/run receipts and inventory N/A reason.
   The runner cannot authenticate a supplied approval or evidence reference;
   the independent reviewer must do that. There is no hidden implementation,
   automated experiment execution, or release decision in this tool.

## Fixed accounting and review

- `inventory ROOT classifications.json` requires an explicit classification
  for every regular file under an isolated application checkout (except root
  .git metadata). Unexpected or missing files fail; symlinks and unmeasurable
  direct files fail. Use a clean implementation-only snapshot, keep hidden
  test data elsewhere, and retain classification rationale for audit. The
  inventory includes content SHA, bytes and nonblank UTF-8 lines. A generated
  file hand-edited by implementation belongs in direct code; reviewers must
  inspect this provenance. Binary vendor/generated/test artifacts are separate
  and marked not text, never silently counted as direct zero.
- Direct categories: declaration, configuration, application, extension,
  gateway, migration, operations. Other categories: generated, vendor, lockfile,
  test. Each path belongs to exactly one category, categories are all present
  in totals (including actual zero). Keep root snapshot and receipt for review.
  For each change run retain separate before/after inventory and exact diff
  evidence. Report changed nonblank-line counts, documented measurement
  method, input/output token counts, and change time separately.
- Each expected slot has all three phase assertion denominators. Unknown or
  duplicate slots/IDs, empty domain selection, missing assertion denominator,
  missing PASS evidence, invalid numerical values, or PASS with any missing
  or non-passing required assertion is rejected. A missing row/assertion is
  NOT_RUN, not removed. Explicit FAIL/TIMEOUT/SKIP/NOT_RUN needs a reason.
  Partial successful assertions are visible separately from attempt success.
- Supply every raw timing/count metric as `{"value": number, "na_reason": null}`
  or `{"value": null, "na_reason": "measurement limitation"}`. Count metrics
  (tokens, repair iterations, change diff, app/infrastructure counts,
  documentation failures) require JSON integers; elapsed seconds may be
  fractional. Never encode missing telemetry as zero. Inventory unavailable requires an explicit reason.
  Original raw observations, artifact receipts and review must be retained; the
  summarized output is not a substitute. Code totals and metric distributions
  include every measured slot, even failures, and publish measured/expected/
  missing counts, median and range, not a success-only average.
- The report groups by domain, interface mode, framework and model family.
  No pooling native and integration, no global success percentage. Compare
  matched preregistered cells only after independent review; zero denominator
  rate and zero comparison baseline reduction are N/A, not 100%. Routine UX0–3
  count is separate from successful function count. An external infrastructure
  service is not automatically an external application workaround.
- Performance, safety, backend correctness and hidden holdout verification
  require separate live evidence, not self-reported measures. The report's
  G6 field stays UNVERIFIED even with approved-plan metadata.


## Public pilot reference inventory (not hidden holdout)

All ten domains have public pilot material. Eight domains have public
reference source (S01/S02/S03/S05/S07/S08/S09/S10); S04 and S06 intentionally
keep the independent reference and holdout under reviewer custody and
publish requirements, examples and acceptance comparators only. Existing
Python pilots retain their own requirements and commands; four new dependency-free Node 18+ pilots S03/S05/S09/S10 cover
membership/department changes, ordered messages, deterministic draft streams,
and typed provider exchange. Use their individual READMEs for provisional
business rules. The new runner only generates public draft observations:

```sh
node tools/benchmark_kit/pilots/public-draft-cli.mjs --domain s03 \
  --input tools/benchmark_kit/pilots/s03/example-input.json --mode both
node --test tools/benchmark_kit/pilots/run-public-draft.test.mjs \
  tools/benchmark_kit/pilots/s03/test.mjs tools/benchmark_kit/pilots/s05/test.mjs \
  tools/benchmark_kit/pilots/s09/test.mjs tools/benchmark_kit/pilots/s10/test.mjs
```

Domain flag is lowercase s03/s05/s09/s10 only. Each new pilot has one
public case per phase, independent mode executions, expected HTTP status
mappings, and explicit synthetic controls. All four new pilots now have a common pinned-observation acceptance comparator,
with explicit domain, phase, mode, exact expected digest and actual trace.
Run `node --test tools/benchmark_kit/pilots/compare-public-draft.test.mjs`. The public runner parses
ordinary JSON (not a strict duplicate-key holdout parser); it is not an
acceptance gate, and it never executes a product, network request, model,
or provider. The 60 public assertion IDs and release gate are unchanged.

## Remaining work

Author final holdout tests/oracles independently from public requirements;
test the oracles against independently written references and ordinary
business-logic mutations; approve representative experiment selection and
versions; run actual CLI/installed SDK and equivalent integration contracts,
then perform fair baseline comparisons under fixed budgets. Track all failed
runs and coverage gaps. No benchmark completion or release claim is made.
