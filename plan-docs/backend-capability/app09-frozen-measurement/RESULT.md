# APP-09 frozen normalized workload measurement — 2026-12-25

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Canonical WBS APP-09 [P1] IN_PROGRESS: 생산성 측정 — 동일 시나리오의 일반 프레임워크 대비 L1/L2/L3/L4/불가 분류 및 코드량 비교. 수용: 업무 단위 분모 고정, backend glue/정의/확장/중복 DTO 및 별도 서버 요구를 각각 집계.

## Reproducible scope and evidence

Freeze previously measured three normalized workloads at source basis 3af20bff90e8e179f794501f7a6ae7682d868e06. Current fixture comparison 003c2e755a979123fd132fb0efdb76ee06c3d5e9: exact definitions/seeds and all basis scenarios remain except Teamdocs TS scenario-only type discrimination correction now merged c2e4e92a295bed3e39926b61644ae0b9b3649a61. Both counted separately as test source, not app code. Exact basis/current connector source pins included.

Measurement performed now from actual local synthetic source files and prior execution receipts (no new framework runs). 15 prior evidence ZIP archives crosschecked: 88 measured source/case/log/receipt file copies byte-identical. Frozen manifest records SHA256 + Git blob hashes and exact physical line ranges. 68 source inventory files. Python measurement script independently validates ordered case marker IDs, expected complete state marker and runner success; 8/8 negative/inventory tests passed (missing/duplicate/reordered/extra marker, missing state, omitted/duplicate case, tampered hash/path, overlapping/gapped line categories, DTO duplication semantics and native denominator).

Run from extracted artifact:
    python -B measure.py
    python -B test_measure.py
All input files supplied. archive_crosscheck.py recreates byte-comparison if prior 15 archives are available in original layout; archive-crosscheck.json preserves actual result and archive digests. build_inputs.py freezes original prior workspaces; included as provenance, not needed for the standalone measurement.

## Business denominator and prior executed evidence
| Workload | Unique normalized REST cases | FastAPI | Django | Nest | Spring | Original native AIP required groups |
|---|---:|---:|---:|---:|---:|---:|
| SaaS | 19 | 19 | 19 | 19 | 19 | 7 |
| Community | 68 | 68 | 68 | 68 | 68 | 15 |
| Teamdocs | 84 | 84 | 84 | 84 | 84 | 10 |
| Total normalized | 171 | 171 | 171 | 171 | 171 | NOT A MATCHED DENOMINATOR |

All 12 framework logs exactly match each workload's ordered required IDs and HTTP/body/full-state markers. 684 previously executed framework-case assertions, NOT 684 distinct business units or new runs. Nest SaaS extra local-real-receipt-abort is excluded from 19. Native AIP SaaS original Python groups, Community 12 TS+3 Py required groups (raw typecheck PASS and count-vs-sum INFO are supplemental), Teamdocs D1–D10 candidate strict+actual group proof; different original test denominators. Actual native AIP 171 normalized REST identical per-case suite NOT_MEASURED (null, not zero). Group-level native logs cannot be counted as the same normalized case or inferred equivalent REST status/body/DB oracle. Exact case manifests preserve actors, requests, expected status/body/effect, and prior independently authored SQL/ORM expectation logic. Workload-specific local case/code adaptations retained.

## Source role measurement (nonblank physical lines, including comments)
Each file exhaustively assigned one non-overlapping auditable role. Mixed business policy/DB/handler remains a separate category, not assumed all plumbing or all algorithms. Backend glue includes scoped imports/initialization/auth/transaction/validation/routing helpers; schema includes SQL DDL/ORM entity declarations. Explicit input DTO includes Pydantic class declarations; inline validation/maps not recast as standalone DTO. Fixture-only setup/seed/oracle, tests, generated SDK bindings, config/dependencies/lock files separated from app-slice numbers. Dense one-line JS/Java/SQL/Python conventions make raw physical LOC a weak complexity proxy. This is actual **source inventory**, no savings percentage or code-size equivalence.

| Workload/framework | Definition | Glue | Mixed policy/data | Schema/model | Explicit DTO | Extension |
|---|---:|---:|---:|---:|---:|---:|
| SaaS AIP | 88 | 0 | 0 | 0 | 0 | 0 |
| SaaS FastAPI | 0 | 39 | 58 | 5 | 24 | 0 |
| SaaS Django | 0 | 42 | 74 | 45 | 0 | 0 |
| SaaS Nest | 0 | 59 | 64 | 5 | 0 | 0 |
| SaaS Spring | 0 | 52 | 56 | 45 | 0 | 0 |
| Community AIP | 63 | 0 | 0 | 0 | 0 | 0 |
| Community FastAPI | 0 | 30 | 96 | 8 | 10 | 0 |
| Community Django | 0 | 42 | 113 | 49 | 0 | 0 |
| Community Nest | 0 | 64 | 111 | 6 | 0 | 0 |
| Community Spring | 0 | 57 | 110 | 48 | 0 | 0 |
| Teamdocs AIP | 77 | 0 | 0 | 0 | 0 | 0 |
| Teamdocs FastAPI | 0 | 26 | 132 | 5 | 17 | 0 |
| Teamdocs Django | 0 | 41 | 134 | 39 | 0 | 0 |
| Teamdocs Nest | 0 | 63 | 118 | 5 | 0 | 0 |
| Teamdocs Spring | 0 | 58 | 110 | 40 | 0 | 0 |

AIP runtime library code excluded as shared infrastructure, likewise third-party framework/library source excluded. Actual AIP app definition includes schema and app-specific rule composition within DSL, not a claim the backend does not exist. Framework source implements selected normalized subset and synthetic auth, differs in scope from full AIP definitions. Counts of zero standalone explicit DTO/extension only for measured files and category; inline DTO or application logic may exist in mixed/glue. Repeated explicit same-resource input DTO field declarations measured via Python AST: SaaS Task classes 5, Community 0, Teamdocs Doc/Share classes 6. Examples: title/version/assignee duplicated in TaskInput and EditInput, Doc version repeated across Draft/Edit/Annotate (2 beyond first), Share grant repeated once. Repeated declarations can express distinct create/update semantics, NOT necessarily redundant code. Other framework inline map/validation DTO duplication not separately measurable in this coarse inventory; no inferred zero-total or equivalent DTO metric.

Full source-file-inventory.csv and source-role-summary.csv preserve exact per-file/source-role totals including fixture setup, state oracle, tests, generated samples and configuration/dependencies. Shared runner/dependency manifests counted once, not replicated for each app.

## L1/L2/L3/L4 and separate server requirements
169 mapped normalized cases have source-only highest necessary L2 declared composition classification (underlying L1 built-in capabilities present; policy/transitions/relations/aggregation composed for app). Case-level rationale and source group in normalized-case-crosswalk.csv. Remaining 2 local SaaS negatives (key mismatch and unauthenticated normalized controls) explicitly unmatched, not unsupported. No L3/L4 needed in these selected declared fixtures, not a product-wide impossibility/support assertion. Unmatched normalized AIP execution remains NOT_MEASURED for every case. Do not sum as supported count.

Actual runtime topology retained: AIP separate native service process + PG synthetic signed local JWT fixture; FastAPI in-process ASGI TestClient/SQLite; Django in-process test client/SQLite ORM; Nest actual loopback HTTP Nest/Express child/Node SQLite file (not TypeORM); Spring actual loopback HTTP Boot/Tomcat + JPA/H2 (not QueryDSL or Spring Security). No separately deployed app-specific extension/server added in these selected synthetic cases; no actual external IdP/infrastructure or production deployment equivalence. Common AIP native DB/service requirements and framework-specific data/auth environments explicitly distinct. Version and execution-boundary receipts are included.

## Remaining APP09 original acceptance
Need matched AIP per-case execution against exact same 171-case oracle and same PostgreSQL/auth/HTTP where valid, with strict native parity before using code-size comparisons. Other Orders/Storefront and real source-app scopes (historical application evidence (retired; not current proof), historical application evidence (retired; not current proof), historical application evidence (retired; not current proof), historical application evidence (retired; not current proof), etc.), worker/extension L4, provider/network and long durable paths, separate process costs, matched repeated agent/human author work and timing/token/productivity evidence not in this frozen comparison. Prior source case IDs and actual receipts are useful but not general business support, speed/LLM-token or efficiency measurements. No percentage reduction, time or cost ranking. No WBS/remote changes or release promotion. APP-09 remains IN_PROGRESS.

Repository note: this directory preserves the tool, exact manifest and derived evidence tables; to rerun the frozen historical comparison place the separately archived exact synthetic inputs in the tool directory as `inputs/`. It is opt-in and not a default CI test. Independent root rerun on the frozen artifact reproduced all 8/8 controls and the same 171/684 denominator.
