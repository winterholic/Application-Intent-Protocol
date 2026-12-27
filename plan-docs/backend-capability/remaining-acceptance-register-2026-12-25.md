# Remaining acceptance register — 2026-12-25

Reconciled 2026-12-27 against main 2f94bcb9 ([ledger reconcile](ledger-reconcile-2026-12-27-claude.md)) and again against main d2ea5d53 ([second reconcile](ledger-reconcile2-2026-12-27-claude.md), SEC-11, SEC-13 and JOB-12 closed); originally reviewed at main 242ab281af893ac5a767ff750a2b5349e8d7fd84. The [existing checklist](framework-completeness-checklist-2026-12-06.md) remains authoritative: **116/126 DONE (92.06%), 1 RESOLVED_BY_DESIGN, 8 IN_PROGRESS, 1 BLOCKED_ENV, RELEASE_BLOCKED**. This companion register does not change any score, support classification or release decision. The 9 still-open rows (8 IN_PROGRESS, 1 BLOCKED_ENV) are kept in the [machine-readable map](remaining-acceptance-register-2026-12-25.json), keyed by original task ID with scope, acceptance, concrete boundary and next proof.


Recent bounded evidence: [portable SDK/worker refusal](portable-sdk-worker-refusal-origin-2026-12-25.md) and [native static rolling overlap](ops11-static-rolling-overlap-2026-12-25.md). No score change.

Recent further evidence: [typed verification pagination](sec09-typed-verifier-keyset-order-2026-12-25.md), [live declared operation](dx01-dx02-live-declared-unavailable-operation-2026-12-25.md), [SSE correlation](sdk-sse-semantic-request-correlation-2026-12-25.md), [offline installed consumers and CLI](offline-installed-sdk-cli-archive-2026-12-25.md), and [Linux release guard](ops10-linux-release-glibc-guard-2026-12-25.md). No score change.

## What is actually needed next

Dependency tags overlap; a row needing a managed-runtime test may also require implementation. Counts are not exclusive blockers or estimates of work completed. In particular, missing implementation means work remains, not that the owner must intervene.

- **supported managed runtime**: 7 rows.
- **distinct native/operational test**: 4 rows.
- **product contract/implementation**: 0 rows.
- **real authorized provider/adapter/device**: 3 rows.
- **human/meter/review**: 2 rows.
- **original policy decision**: 0 rows.

- Current exact Rust source static gates (all 13 original formatting/lint stages), native CLI build and direct core/auth/error-envelope DB checks are green. The next targeted positive managed-worker suite is described in [the G02 runtime prerequisite note](g02-exact-current-engine-clippy-and-runtime-gates-2026-12-25.md). Current environment's mandatory worker isolation refusal occurs before business cases; preserve it as a refusal, not a pass.
- Representative actual native and explicitly application-owned synthetic samples are documented separately (see [the reference fixtures](reference-fixtures/README.md) and commerce evidence). Their compiler-only check is not runtime or production support. Positive real adapters/providers, native platform and human/meter gates need separate evidence; no repeated equivalent synthetic tests or invented numbers.
- Latest distinct direct evidence: [HTTP12 local synthetic delivery](http12-live-local-delivery-operational-reference-2026-12-25.md) and exact source native error-envelope/auth regression. Neither expands managed product capability.
- New public contracts remain work to design and implement, with explicit compatibility, authorization and versioning before enabling. Do not classify an unmet implementation as solely environmental or silently activate a new contract.

## Original IN_PROGRESS rows — next evidence

| ID | Original task | Dependencies | Boundary already verified | Next required proof |
|---|---|---|---|---|
| G-02 | 오늘 안정화 10묶음 검증 | supported managed runtime; distinct native/operational test | Prior exact full source format/build and all 13 static stages green, native direct CORE PG plus auth/error tests; latest selected portable SDK regression 566/566 twice (retained compatible codegen). 2026-12-27: every individual regression is green on hosted Linux in dispatch workflows, but `Verify` has no green run at any SHA (latest 52015460179 at 41f793c0). | One fixed SHA with a green `Verify` (fmt/build/clippy plus the Rust/TS/Python/PG regressions), failures and not-run separated. |
| RT-08 | S3/GCS 운영 지원 | real authorized provider/adapter/device | Historical/local S3-compatible evidence only; real cloud provider unverified. MinIO and fake-gcs only (object-storage run 52003263974). Status BLOCKED_ENV since 2026-12-27. | Approved disposable AWS S3/GCS IAM/CORS/expiry/multipart interruption/cleanup and exact provider receipt. |
| RT-12 | MongoDB/Redis 활용 | real authorized provider/adapter/device; supported managed runtime | Historical/portable adapter grants and prefix limits only. 2026-12-27: Redis ACL user, Redis TLS and Mongo replica-set retry green (Native store hardening 51930988190, 51937365107). | Run `native_capabilities`, `redis_fault_injection`, `mongo_fault_injection` (prefix, lost reply, idempotency) in a green non-Verify workflow. |
| OPS-09 | 장시간 부하·회복력 | distinct native/operational test; supported managed runtime | Direct native load/soak and limited recovery bounded. 2026-12-27: pool sweep, overload, killed worker, lost instance, memory bound, 30 s native soak with a DB fault, toxiproxy partition, MySQL resilience (ops-gaps 52014163319). | A multi-hour soak with a leak trend. |
| OPS-10 | 배포·플랫폼 | real authorized provider/adapter/device; supported managed runtime | Actual local archive switch/revert two retained 1.0.0 engine revisions 54/54 and independent raw 30/30. Existing release glibc ceiling rejected both incompatible debug binaries 2/2; compliant release artifact/native matrix not verified. 2026-12-27: fresh install and upgrade on ubuntu-24.04, ubuntu-24.04-arm, macos-15-intel (52014163319) and macos-15 arm64 (52003308338). | Release archive or container install (no release exists), macOS arm64 in the newest run, Windows policy. |
| OPS-12 | 운영 문서 및 지원 게이트 | supported managed runtime; human/meter/review | Exact source/static build proof and capability artifact accounting, release still blocked. Scoped evidence in `ops12-scoped-evidence-2026-12-26.md`; no green `Verify`. | Green `Verify` plus a release-gate review; do not publish. |
| DX-08 | 시작 템플릿·문서 | human/meter/review; supported managed runtime | Prior actual moved native installed consumer examples; fresh offline SDK consumers3/3 and local CLI archive switch/revert54/54. Independent human fresh walk-through and actual managed templates remain. 2026-12-27: fresh-clone runner executes every template's documented commands, stale-example detection, two fresh AI readers (SDK semantic 52012730740). | Independent human fresh-checkout run. |
| APP-10 | 통합 회귀·독립 리뷰 | supported managed runtime; distinct native/operational test | Prior representative native fixtures/build, latest portable selected566/566 twice, worker frame10/10, SDK semantic fixes365/181/strict1, local package consumers3/3. Same-SHA managed matrix remains unrun. 85/85 required scenario call sites cross-checked statically ([crosswalk](app10-current-fixture-crosswalk-2026-12-26-dot.md)); execution not observed. | Same-SHA full representative matrix (`expr-apps/run.mjs`, only in `Verify`) and independent raw-evidence review. |
| SEC-01 | 공개 count 가시성 | distinct native/operational test | Decision recorded (fail-closed default, explicit `release count public`, [decision](../decisions/SEC-01-public-count-visibility-2026-12-26-claude.md)). MySQL `mysql_read_http` count assertion green in Database contracts 52014651136. | PostgreSQL `spike-v2-read aggregate_row_policy`, `aip-cli service_flow` public-count matrix and v1 advisory tests executed once in a green Linux run (hidden-row inference and caller-filter counterexamples). |

## Original BLOCKED_DECISION rows

None remain (2026-12-27). DATA-14, DATA-21 and DATA-22 were decided on 2026-12-26 and are closed on evidence (DONE, DONE, RESOLVED_BY_DESIGN). SEC-01 was decided the same day and is IN_PROGRESS on its own evidence (row above). See [ledger reconcile](ledger-reconcile-2026-12-27-claude.md).

No new blanket WBS status, release claim, production data or authorization scope is introduced. Update this register when actual new evidence changes a boundary; continue independent runnable work, and do not repeatedly attempt the same unchanged worker/provider/device gate.
