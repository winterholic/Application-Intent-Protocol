# AIP repository agent instructions

## Scope and authoritative documents

This file governs repository-wide execution cadence; it does not authorize new product semantics, scope expansion or release. Follow narrower agent instructions where present. Read the current main and the relevant code before editing.

- [Founder principles and design gates](docs/PRINCIPLES.md)
- [Framework completeness checklist and evidence ledger](plan-docs/backend-capability/framework-completeness-checklist-2026-12-06.md) (canonical backlog and acceptance state)
- [CORE/SEC/RUN/SDK/DX enhancement plan](plan-docs/enhancement-20261206.md) (canonical stabilization work)
- [Release gate](product/RELEASE-GATE.md) and [support policy](product/SUPPORT.md)
- Product path: `aip service`; do not count PoC or adapter-specific work as formal support.

## Mandatory execution cadence (founder instruction, 2026-12-11 to 2026-12-13)

A request to continue AIP work authorizes continuous work on the remaining approved backlog, not a single bug, test, file or commit. A commit is a checkpoint, not a session boundary. The user should not need to say "continue" after each one.

1. Refresh main; read current acceptance rows and recent evidence, inspect overlapping changes, and choose the next cross-layer outcome. Group related defects across compiler/facts, planners, both relevant relational adapters, runtime, SDK and regression evidence. Do not mechanically change unaffected layers.
2. Execute a substantial vertical package, including independent related fixes and regression sources, rather than presenting one isolated fix as the result. Use small safe commits internally, push each coherent checkpoint to main, then refresh main and continue immediately. Preserve concurrent edits; never force-push or reset another worker's work.
3. At a checkpoint, distinguish implementation, executed verification, unexecuted regression source and actual acceptance. Update the existing ledger with source SHA, commands/results or precise environment blocker. Do not duplicate the backlog, reimplement finished work or inflate DONE counts.
4. Continue through the next package without requesting approval unless there is a genuinely new public DSL/wire/fingerprint, authorization model, schema migration, ABI, release or production decision. Isolate blocked decisions and keep working on independent approved paths. No release, tags, package publication or production DB changes.
5. End a session only when all feasible approved work is exhausted, the user stops it, or an actual execution/tool/session limitation prevents continuing. Report the exact stopping reason, last pushed SHA, remaining package, files/tests and concrete next step. Never claim an agent was launched, a test passed or a commit was pushed without evidence. No arbitrary cap on number of commits.

## Current execution queue (2026-12-13; re-read live checklist before use)

This is a work grouping, not a new backlog or a change to acceptance criteria. Snapshot: 126 tracked items, 24 DONE, 98 IN_PROGRESS, 4 BLOCKED_DECISION (G-05 evidence standard and bounded RT-09 reconciliation accepted; release gate remains blocked). Recent work through `56f66b7` includes MySQL scalar/session/effect identity and exact metadata comparisons, compose source authorization, and worker callback grants/deadlines. Do not redo those fixes. The latest evidence ledger reports Rust compilation, formatting, actual PostgreSQL/MySQL and CI as unexecuted; verify this against the current main and environment, not an earlier success.

| Package | Existing IDs | Outcome / execution scope |
| --- | --- | --- |
| A — security + managed execution | SEC-02/03/04/05, EXEC-03/04/08/11, related SEC-11/13/12/14/15 and RUN-09/12/13 in enhancement plan | Audit caller/subject/resource identity and grants from request through direct read/apply, compose, worker callbacks and durable execution; align existing PostgreSQL/MySQL authorization, deadline, cancellation and error contracts; regress cross-tenant attempts, grant substitution, revoke races, malformed results and unknown commits. Distinguish current explicit policies from unapproved implicit tenancy/RBAC changes. |
| B — durable effects + communications | JOB-01/07 then related JOB, HTTP, RT; RUN-10/11 | End-to-end journal/lease/retry/unknown outcome and external-effect recovery; ensure replay does not create duplicate effects, authorization remains enforced, cancellation/settlement remain honest; use provider fixtures and existing contracts. |
| C — remaining capability + developer workflow | remaining SEC/EXEC/JOB/HTTP/RT, OPS, DX, APP plus G | Reuse implemented features, audit actual product paths and adapters, close gaps with source/test evidence, update support claims only when justified, run representative application scenarios, validate generated bindings and documentation parity. Do not turn decision-gated features into implicit implementations. |

DATA has 21 DONE and three decision-blocked items (DATA-14/21/22); SEC-01 is also decision-blocked. Recheck the canonical rows rather than treating this snapshot as mutable progress. Independent CORE/SDK defects may be grouped into any package when directly relevant. G/P0 verification is a cross-cutting obligation, not a reason to halt independent safe implementation.

## Verification throughput and release safety

- Development CI is manual by founder decision. Do not restore push/PR automatic workflows. Do not run the entire release suite after every checkpoint.
- Probe actual toolchain/environment once per session: Rust/cargo/rustfmt, Node/Python, disposable PostgreSQL/MySQL, git and available remote workflow dispatch. Run available cheap targeted checks as work proceeds; avoid repeated identical environment probes per bug.
- Accumulated uncompiled Rust and unexecuted DB regression source are verification debt. Prioritize a consolidated compile/fmt and focused regression pass at the next capable environment, while preserving the approved code-first cadence. If missing tools prevent execution, keep implementation moving on independent feasible work and record the precise missing checks once for the package; do not mark acceptance complete.
- When the required environment is available, run focused checks for the affected paths using repository commands and disposable fixtures; run the full candidate workflow on a deliberately selected SHA according to the release gate (`gh workflow run release-candidate.yml --ref main`, when authorized/available). Record exact SHA; a prior success is not evidence for changed main. Never weaken checks to pass.
- Do not equate manual CI with release approval. Keep RELEASE_BLOCKED until the actual release gate and independent review requirements are met.

## Checkpoint report format

Report a whole package: outcome, IDs addressed, changed layers, checkpoint SHA(s), verification actually run, remaining acceptance/decision/environment blockers, next package. Counts are read from the canonical checklist; code changes alone do not imply DONE. Avoid a separate user turn just to announce an intermediate commit.
