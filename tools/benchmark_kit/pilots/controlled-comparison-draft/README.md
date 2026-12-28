# Controlled S04/S06 comparison — draft for review, never an execution instruction

This proposal is based on public main `0b827ca350e509fdb272df06540fbd1a1e5b8be4`.
Only the public requirements, canonical validation standard and measurement kit
were used. Prior exploratory implementations/results and reviewer-only holdouts
are not inputs to this draft or permitted inputs to the formal implementers.

## Proposed narrow formal sample

Two domains (S04 scheduling, S06 content catalogue) × two interface modes ×
two products (candidate AIP, comparator FastAPI) × two independent model-family
slots × three repetitions = **48 attempts**, or 144 cumulative phase slots.
Both products implement the exact same independent initial requirement and
two subsequent changes. This is a narrow representative comparison, not
evidence for the other eight domains or a release verdict.

Each attempt starts from a fresh independent session and empty application
checkout. Release the initial requirement, freeze its source and test
milestone, then release the first change, freeze again, then the second.
Preserve the database and source lineage within that attempt, but never share
code, held-out outcomes, or session state across attempts. Independent reviewer
executes the sealed oracle after implementation freeze; no post-hoc partial
budget increase or cherry-picking. New formal held-out inputs must be sealed
by the independent reviewer before implementations begin; prior exposed
exploration cannot become new holdout evidence.

## Make the interfaces comparable

- Native means actual local HTTP with each product's normal public contract.
  For AIP, official installed CLI/SDK and native wire; for FastAPI, normally
  installed FastAPI and its idiomatic documented HTTP interface. Normalize
  observed business semantics using a reviewer adapter; do not enforce AIP
  wire on the comparator or compute business logic in the harness.
- Integration means actual local HTTP with the exact public S04/S06
  method/path/body/query/response and status. Capture status/body directly,
  no inference from expected outcome. Count any generated gateway separately
  and all authored gateway, provider glue, config and operations source
  as direct application LOC. Native and integration are distinct sample cells.
- Actual PostgreSQL is required on both sides at the same pinned version,
  settings and capacity. Both applications use isolated disposable databases,
  preserving them across their own two changes. S04 reviewer-controlled test
  clock and S06 common local file-backed synthetic fixture stores are
  deterministic support infrastructure, not actual third-party provider proof.
  Record fixture/version/digest and count application-specific integration code.
  The harness never substitutes direct DB mutation for observable application
  requests. Live network and provider access are restricted equally.
- Same OS/image/resources, pinned toolchains, pre-provisioned allowed ordinary
  dependencies, public documentation snapshot, and same tools/permissions.
  Compare per exact model family/version, interface mode and repetition; do not
  pool unlike runs or announce a global superiority score.

## Budget decision (not authorized)

Proposed caps per attempt: initial 20 minutes / 30k input / 8k output tokens;
each change 10 minutes / 15k input / 4k output tokens. Aggregate ceilings for
48 attempts are 32 sequential wall-clock hours of attempt budgets, 2.88 million
input and 0.768 million output tokens, **not actual use or a price estimate**.
Parallel runtime and provider billing are not estimated. Exact model-family
names, provider/model immutable revisions and settings, token telemetry,
spending limit/currency, and approval are unresolved. No model runs or spend
authorized. Within any matched cell the same caps apply to both products; no
selective budget extension after results. Separate common setup/evaluation
time from application-specific authoring time and measure both consistently.

A smaller optional infrastructure dry-run is four fresh attempts (S04 two
modes × two products, a single selected model family and one repetition).
It validates installation/driver/measurement plumbing, not comparative
performance. It needs its own approved scope and budget, and cannot be reused
or credited as one of the formal 48 slots.

## Measurements and thresholds

Use the existing measurement kit. Record exact source/install/transport
receipts, per-phase snapshot and diff, actual direct LOC (declarations,
config, application, extensions, gateway, migration, operations), separate
generated/vendor/lock/test LOC, elapsed time to first run and acceptance,
input/output tokens, repair count, documentation failures, external
application vs infrastructure services, and independently assessed UX0–5.
Retain every registered failure, timeout, skip and missing attempt or
assertion. Unavailable telemetry is N/A with reason. Report measured/expected,
median/range, success fraction and raw failures; no success-only favorable
comparison or zero-baseline division. Change time is proposed primary
change-effort metric; also report tokens and diff independently.

Canonical proposed goals unchanged: direct LOC reduction 70%, tokens 50%,
initial development time 50%, change effort 70%, ordinary UX0–3 85%, required
assertions 100%. None is approved. This small deterministic sample does not
establish performance tolerance or actual safety/operational gates. Agree
separate comparable performance workload and tolerated limits before formal
scoring; no average can override a required assertion failure. Do not lower
thresholds, select best trials or narrow denominators after viewing outcomes.

## Review and conversion to formal preregistration

```sh
python3 -m unittest discover -s tools/benchmark_kit/pilots/controlled-comparison-draft -v
python3 tools/benchmark_kit/pilots/controlled-comparison-draft/validate_proposal.py \
  tools/benchmark_kit/pilots/controlled-comparison-draft/proposal.json --repo .
```

The validator expands fixed proposed slot IDs, confirms no fake selection,
approval or outcome, and enumerates unresolved fields. It intentionally
cannot execute experiments or approve them.

1. Reviewer confirms exact public packet/source pins, actual live driver and
   provider/clock fixture, seals the new private oracle with independent
   mutation review and fixes assertion denominators before implementations.
2. Select actual framework install/lock versions, two independent model
   identities, tool permissions/env and compute caps, common dependency
   snapshot, attempt-order seed, formal cost limit and performance tolerance.
3. Record explicit owner approval of selected sample, budget, targets and any
   relevant decisions. Reviewers retain private holdout details separately.
4. Create a **new** formal plan conforming to `measure.py` with fixed framework
   roles/versions, model/provider profiles, unique attempt IDs, registry/
   holdout commitments, approval reference and pinned canonical digest.
   Do not mutate the draft into a retrospective approval.
5. Only then execute approved independent sessions and score according to
   the sealed conditions. Actual formal artifacts and all observations remain
   separate from this proposal.

G6 remains UNVERIFIED. No actual comparator run, no hidden material, no
release gate change, no product support or cost claim is made by this packet.
