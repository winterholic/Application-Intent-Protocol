# AIP repository agent instructions

## Scope and authoritative documents

This file governs repository-wide execution cadence; it does not authorize new product semantics, scope expansion or release. Follow narrower agent instructions where present. Read the current main and the relevant code before editing.

- [Founder principles and design gates](docs/PRINCIPLES.md)
- [1.0 product standard and execution checklist](plan-docs/1.0-product-standard/README.md) (current product target and implementation acceptance)
- [Framework completeness checklist and evidence ledger](plan-docs/backend-capability/framework-completeness-checklist-2026-12-06.md) and [FINAL-01~18](plan-docs/final-1.0/LEDGER.md) (historical backlog and reusable evidence; not automatic acceptance under the new standard)
- [CORE/SEC/RUN/SDK/DX enhancement plan](plan-docs/enhancement-20261206.md) (previous stabilization work and evidence)
- [Release gate](product/RELEASE-GATE.md) and [support policy](product/SUPPORT.md)
- Product path: `aip service`; do not count PoC or adapter-specific work as formal support.

## Product-standard guard (2026-12-28)

The founder's clarified goal is to maximize requirement expressiveness while minimizing unjustified implementation choices, repeated application code and development/maintenance effort. These goals are complementary, not competing. Read the new product vision, capability standard, checklist, validation and release gates before work. Strong defaults, partial overrides, composition and managed extension are required evaluation axes. External infrastructure is legitimate; app-specific gateway or extension code for ordinary requirements is a product gap, not automatic DONE. Never turn a design target, proposed syntax or unmeasured benchmark threshold into a current support claim. Preserve founder decision boundaries.

## Mandatory execution cadence (founder instruction, 2026-12-11 to 2026-12-13)

A request to continue AIP work authorizes continuous work on the remaining approved backlog, not a single bug, test, file or commit. A commit is a checkpoint, not a session boundary. The user should not need to say "continue" after each one.

1. Refresh main; read current acceptance rows and recent evidence, inspect overlapping changes, and choose the next cross-layer outcome. Group related defects across compiler/facts, planners, both relevant relational adapters, runtime, SDK and regression evidence. Do not mechanically change unaffected layers.
2. Execute a substantial vertical package, including independent related fixes and regression sources, rather than presenting one isolated fix as the result. Use small safe commits internally, push each coherent checkpoint to main, then refresh main and continue immediately. Preserve concurrent edits; never force-push or reset another worker's work.
3. At a checkpoint, distinguish implementation, executed verification, unexecuted regression source and actual acceptance. Update the current checklist and relevant historical evidence references with source SHA, commands/results or precise environment blocker. Do not duplicate the backlog, reimplement finished work or inflate DONE counts.
4. Continue through the next package without requesting approval unless there is a genuinely new public DSL/wire/fingerprint, authorization model, schema migration, ABI, release or production decision. Isolate blocked decisions and keep working on independent approved paths. No release, tags, package publication or production DB changes.
5. End a session only when all feasible approved work is exhausted, the user stops it, or an actual execution/tool/session limitation prevents continuing. Report the exact stopping reason, last pushed SHA, remaining package, files/tests and concrete next step. Never claim an agent was launched, a test passed or a commit was pushed without evidence. No arbitrary cap on number of commits.

## Acceptance discipline

For every task, report UX0–UX5 attainment, the app-authored work removed, partial-override behavior, composition and the actual product evidence. Keep ordinary requirements that still require external app code visible as product gaps. Review the initial dependency map in the current checklist; independent work may proceed before unrelated acceptance, and RC-01 must reconcile all 126 historical IDs and FINAL evidence without copying legacy DONE. Do not alter fixed measurement denominators or lower goals after observing results. Both the existing technical release gate and the new product-value gate are required; P1/P2 priority is not permission to weaken existing safety or compatibility. Reviewers must verify the current candidate and the full active P0 set, not just a progress percentage.

## Current execution queue (2026-12-28)

Use the [new implementation checklist](plan-docs/1.0-product-standard/04-IMPLEMENTATION-CHECKLIST.md) as the current work queue. First priority is the founder-requested existing repository cleanup and spike/product architecture refinement (PHI/CLEAN/ARCH); independently establish baseline crosswalk (RC-01) and independent test kit without waiting on unrelated work. Continue through shared semantics/defaults, core capabilities, managed execution, AI/DX/operations, benchmark and release packages according to dependencies. Existing 126-item and FINAL ledgers are preserved as evidence. Do not reimplement previously verified features; verify them against new acceptance criteria.

Assign one owner to shared paths, use independent implementation and review tracks, and keep a queue of blocked decisions/environment issues, remaining acceptance and next executable task. Supervisor review must check fidelity to the product vision, not just task liveness. Do not claim agents were started or tests run without evidence. No new repository, migration to another repository, history rewrite, deletion of repository, visibility change or publication before explicit founder instruction.

## Verification throughput and release safety

- Development CI is manual by founder decision. Do not restore push/PR automatic workflows. Do not run the entire release suite after every checkpoint.
- Probe actual toolchain/environment once per session: Rust/cargo/rustfmt, Node/Python, disposable PostgreSQL/MySQL, git and available remote workflow dispatch. Run available cheap targeted checks as work proceeds; avoid repeated identical environment probes per bug.
- Accumulated uncompiled Rust and unexecuted DB regression source are verification debt. Prioritize a consolidated compile/fmt and focused regression pass at the next capable environment, while preserving the approved code-first cadence. If missing tools prevent execution, keep implementation moving on independent feasible work and record the precise missing checks once for the package; do not mark acceptance complete.
- When the required environment is available, run focused checks for the affected paths using repository commands and disposable fixtures; run the full candidate workflow on a deliberately selected SHA according to the release gate (`gh workflow run release-candidate.yml --ref main`, when authorized/available). Record exact SHA; a prior success is not evidence for changed main. Never weaken checks to pass.
- Do not equate manual CI with release approval. Keep RELEASE_BLOCKED until the actual release gate and independent review requirements are met.

## Checkpoint report format

Report a whole package: outcome, IDs addressed, changed layers, checkpoint SHA(s), verification actually run, remaining acceptance/decision/environment blockers, next package. Counts are read from the new canonical checklist; code changes alone do not imply DONE. Report UX changes, verification and release gate state separately. Avoid a separate user turn just to announce an intermediate commit.
