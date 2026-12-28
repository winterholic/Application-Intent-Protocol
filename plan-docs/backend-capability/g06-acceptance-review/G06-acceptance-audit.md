# G-06 canonical acceptance audit — 2026-12-25

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.
**Bounded normalized comparison: 20/20 workload-framework cells actually passed; full original G-06 acceptance not established.** This is an evidence audit, not a WBS edit, new test run, release support decision, or speed/LOC ranking.

## Canonical scope
Current main WBS `plan-docs/backend-capability/framework-completeness-checklist-2026-12-06.md`, exact fetched blob `41ee7769fac0e6e85aa3c64be6284f6aaa31d888`, line 58:
> **G-06 [P1] 비교 기준선 구축 [IN_PROGRESS]** — Spring Boot+JPA/QueryDSL, Django ORM, FastAPI, NestJS 등 공식 문서와 실제 앱의 동일 업무를 비교; 공식 모듈과 서드파티 구분. **수용:** 시나리오마다 입력·기대 출력·권한·DB 효과·실패 조건 및 출처 고정.

The selected five representative synthetic business fixtures have complete fixed normalized input, actor, expected response (HTTP status + JSON), expected DB effect/failure, and pinned canonical source. Independent oracles derive expected full ordered business and receipt rows from hardcoded seed/effects, never observed response. All 20 archives were reopened and integrity-checked: byte-for-byte equal shared case manifest and oracle across each four-framework set, exact case ID list and named PASS exactly once per selected final log, no failed final test receipt, extras independently checked. The companion JSON supplies exact per-cell archive SHA256, byte length, Library ID, final log path/hash, manifest/oracle hash and canonical source pins. This is archive/log reconciliation, **not** a fresh execution of those 20 tests.

## Same normalized workload matrix
| Workload | FastAPI | Django ORM | NestJS | Spring Boot+JPA |
|---|---:|---:|---:|---:|
| SaaS | 19/19 | 19/19 | 19/19 | 19/19 |
| Community | 68/68 | 68/68 | 68/68 | 68/68 |
| Teamdocs | 84/84 | 84/84 | 84/84 | 84/84 |
| Orders target-A (declarative direct) | 21/21 | 21/21 | 21/21 | 21/21 |
| Storefront (synthetic local payment double) | 76/76 | 76/76 | 76/76 | 76/76 |
| **Sequential totals per framework** | **268/268** | **268/268** | **268/268** | **268/268** |

**268 distinct normalized cases, 1,072 successful framework-case invocations, 20/20 tested cells.** These are not 1,072 distinct canonical AIP scenarios. Deliberate negative/business-limitation cases passing are expected refusal or expected known unsafe outcome, not a blanket product security pass.

Five exact common source/contract manifests (Git blobs):
| Workload | Shared cases manifest | Independent contract/oracle |
|---|---|---|
| SaaS | 97e02e7c7049ff9308dee55a14141976f96c0b23 | bbe57151dd31cb523c51e69b58d34eccbb681f81 |
| Community | 2734c2dbe48d107e7d638c2d90ebbfb45d6c93e5 | 687e1cef87a85ebc9be46f77a111b97a2f7a9e75 |
| Teamdocs | 2562cae19a6cb6c2431fe54b22ed228180145b05 | 2b6c3ea802283e854e9b42197814de55950487f9 |
| Orders | c34af6a7773cd6479dbb36fefec1876f8fc42dbb | d8ece86e9cfc949349edce85eaadd70a41ec2790 |
| Storefront | 985694a8de85fed374fccdb12395e9580183de6d | 0d08462c8a2420a5e31701439a8f27caf7dd6807 |

AIP canonical source baseline 3af20bff90e8e179f794501f7a6ae7682d868e06 across manifests. The companion machine-readable audit enumerates definition/seed/scenario/worker-file Git blob pins and verifies actual archive bytes against identical manifest+oracle. Java expected vectors are generated independently from those same manifests/effects (not responses). For Teamdocs the unmodified corpus corresponds to original canonical source; later native scenario-only resource-discriminant correction is separate and transparently recorded.

## Actual framework versus official docs vs optional third-party
Reviewed primary official sources, version as actually executed where available, prior exact source pins preserved. Core mechanisms are not automatic business authorization, receipt durability or product support.

| Stack actually executed | Official/core mechanisms exercised | Separate dependency/provider, optional integration, untested distinctions |
|---|---|---|
| FastAPI 0.141.1 | Real routes, dependency-resolved synthetic actor, validation/response, in-process ASGI TestClient; Python sqlite3 prepared SQL | Starlette1.6.0, Pydantic2.13.4, httpx0.28.1 separate dependencies; Python standard SQLite binding. SQLAlchemy/SQLModel optional and **NOT_RUN**, not FastAPI's built-in ORM. |
| Django ORM 5.2.20 LTS | Real native Django Client/views/JsonResponse, ORM models, QuerySet, F/Q/Case, aggregates, atomic; six arrivals/commerce uses separate file SQLite DB thread connections | Django ORM is core; DRF and alternative DB drivers separate; DRF **NOT_RUN**. asgiref/sqlparse separate pinned dependencies. |
| NestJS 12.7.6 | Official controller/guard/module, Express-platform adapter, real loopback HTTP; Node sqlite synchronous prepared SQL | Express underlying platform dependency, Node SQLite is Node core, not Nest's ORM. Official optional @nestjs/typeorm integration uses external TypeORM. **TypeORM/Prisma NOT_RUN**. |
| Spring Boot 4.0.10 + JPA | Official Boot starter/MVC/Tomcat HTTP, Spring transactions, Jakarta JPA EntityManager+JPQL; H2 via JDBC, raw JDBC oracle | Hibernate7.2.25.Final (separate JPA implementation), H2 2.4.240 separate DB; Spring Data JPA repository interfaces not used. Querydsl optional separate framework (both upstream and community fork), **QueryDSL NOT_RUN**, Spring Security **NOT_RUN**. |

Exact primary documentation:
- Spring Boot 4.0.10 [SQL/JPA](https://docs.spring.io/spring-boot/4.0/reference/data/sql.html), Spring Data JPA 4.0.10 [Querydsl extension](https://docs.spring.io/spring-data/jpa/reference/4.0/repositories/core-extensions.html) (explicit external Querydsl, optional extra deps and annotation processing; OpenFeign fork best-effort support), [transactions](https://docs.spring.io/spring-data/jpa/reference/4.0/jpa/transactions.html), [query methods](https://docs.spring.io/spring-data/jpa/reference/4.0/jpa/query-methods.html); [Spring Security7.0 method auth](https://docs.spring.io/spring-security/reference/7.0/servlet/authorization/method-security.html) documented only. Versions first-party source display verified manually. Querydsl named in WBS but no Q-type annotation processing/dependency or actual Querydsl code was exercised; BOM metadata alone is not a run.
- Django 5.2 LTS [release](https://docs.djangoproject.com/en/5.2/releases/5.2/), [5.2.20](https://docs.djangoproject.com/en/5.2/releases/5.2.20/), [QuerySet](https://docs.djangoproject.com/en/5.2/ref/models/querysets/), [F expressions](https://docs.djangoproject.com/en/5.2/ref/models/expressions/), [transactions](https://docs.djangoproject.com/en/5.2/topics/db/transactions/), [aggregates](https://docs.djangoproject.com/en/5.2/topics/db/aggregation/), [test client](https://docs.djangoproject.com/en/5.2/topics/testing/tools/). This actually uses 5.2.20, not 6.0 as originally proposed.
- FastAPI official 0.141.1 tag [dependencies](https://fastapi.tiangolo.com/tutorial/dependencies/), [SQL database tutorial](https://fastapi.tiangolo.com/tutorial/sql-databases/), [testing](https://fastapi.tiangolo.com/tutorial/testing/); source doc blobs 0bf651adb645ee5ec0b01f3553e35e85a20463ec, 6984fdbb748c008729871b9ddb19b77629fffd60, 1c9473cb8a685556e29510dd5c2253fa05bc778d respectively (prior exact docs tag verification).
- NestJS [release 12.7.6](https://github.com/nestjs/nest/releases/tag/v12.7.6), [controllers](https://docs.nestjs.com/controllers), [guards](https://docs.nestjs.com/guards); official GitHub docs pinned commit 42ad2463a32ad59a0d5c5821fb764c0d3c51b4d7, guards blob781a1e6626a10651a589b40dcf46baf0d2568fe6 and [TypeORM integration](https://github.com/nestjs/docs.nestjs.com/blob/42ad2463a32ad59a0d5c5821fb764c0d3c51b4d7/content/data/typeorm.md) blob b2fbcec53eca643c67f20e0e5eefdc06e59032be; [TypeORM transactions](https://typeorm.io/docs/transactions/) primary rolling docs. TypeORM live Nest page not accessible in this run; pinned official source used. Node [SQLite API](https://nodejs.org/download/release/latest-v24.x/docs/api/sqlite.html). TypeORM is documented, not installed/executed.

## Extras and adapted limitations
Separate from 268/framework:
- Orders each framework: two groups of six simultaneous arrivals, 2 successes/4 refusal, stock0/whole winning DB effects. Eight groups, 48 HTTP-like arrivals total across four; only Nest/Spring actual socket HTTP, FastAPI/Django in-process request clients. Django independent SQLite connections/IMMEDIATE, FastAPI RLock/SQLite, Nest synchronous event loop/SQLite, Spring H2 coarse PESSIMISTIC_WRITE transactional allocator. No equal PG row-lock semantics. Target-A intentional limitation replicated in all four: client total1 accepted vs authoritative line200, line-only create does not decrement stock. Not secure checkout.
- Storefront each framework: three separate arrival groups, checkout 4→2, cancel2→1, synthetic callback2→1 (12 groups, 32 arrivals across four); four separate synthetic local lost-ack controls, one submission, explicit actor-scoped receipt reconciliation, no auto retry or external provider. Paid cancellation leaves ledger/paid, **not a refund**. Source exposes authorized gateway direct pay, no safety claim that gateway cannot bypass ledger. Worker/real provider/compensation/settlement NOT_RUN. FastAPI/Nest local serialization, Django file connection transactions, H2 coarse allocator; no PG concurrency parity.
- Additional omission/seed guards and SaaS Django/Nest receipt-insert transactional fault controls remain separate.
- All use normalized small integer IDs, adapted HTTP statuses/short codes, source-selected rows and business effects. SQLite and H2 are distinct from native PG. Spring Orders/Storefront synthetic transaction-locked allocator ensures contiguous rollback IDs for common oracle, not actual PG sequence behavior. No performance/LOC comparison and no claim of equal production deployment.

## Actual native AIP evidence (different denominator / incomplete matched adapter)
- SaaS: native original unmodified Python seven named scenario groups PASS on 63f80f64/PG17.12; original runner steps manually reproduced due tsc prerequisite. Not 19 normalized operations exactly; omitted source parity includes transitions, aggregate/cursor/delete cascade. Archived with SaaS FastAPI receipt.
- Community: exact retained d0088ad actual native canonical TS12/Py3 two runs + strict TS, independent DB25/25, APP01 libfile_26a7df6f175081919d4f2c56936f47fb. Native groups not 68 normalized cases and original app historical application evidence (retired; not current proof) parity not demonstrated.
- Teamdocs: original strict typecheck RED on d0088ad (brand union), scenario-only checked resource narrowing candidate c2e4e92a295bed3e39926b61644ae0b9b3649a61 with actual native strict compile + D1–D10 10/10 and exact full final rows 5/5, libfile_55d4397ca51c8191a84a6f2f8927e973. Candidate test source only, not latest rebuilt original binary; no 84 normalized AIP adapter run.
- Orders target-A: native exact canonical8/8+strict TS, actual PG 6 buyers per group2/4 and DB10/10, APP03 libfile_85009b7f16f481919b8c16d972c91742. Intended forged total limitation replicated. Separate analytics27/27 not part of common corpus.
- Storefront native managed extension and orders target-B **NOT_RUN in this comparison**; no claim from target-A, no native AIP matched 76-case execution. User's production source app/worker/payment/provider/compensation parity absent.

## Decision boundary
**For the bounded chosen corpus:** the explicit per-case acceptance artifacts (input, expected output, authority, DB effect, failure, pinned source) are present and actual cross-framework comparisons pass. There is no missing one of the 20 selected normalized cells. 
**For literal original scope:** Querydsl is explicitly named and has only official-doc comparison, not actual exercised baseline. Actual AIP does not yet run the same normalized corpus across all five workloads; native evidence uses different original scenario groups and Storefront/managed workers missing. TypeORM is not required by the verbatim G06 row but is an optional documented Nest integration, not measured; do not conflate it with Nest actual. Production-equivalent same database/HTTP/auth/worker conditions and original source-app parity not proved. Thus do not claim full G-06 closure absent a documented bounded scope decision or actual QueryDSL + remaining matched AIP/worker evidence. No WBS mutation performed.

Independent root archive reconciliation re-executed: 20/20 exact cells and identical report Git blob 772ffe6afd940d3b6f43c1b295ed3f41b35ed4f3. To reproduce the audit provide the twenty named prior evidence archives next to the script; not a default CI gate. Subsequent separate AIP normalized native comparisons now cover [SaaS 18/19](../app09-saas-matched-native-2026-12-25.md), [Community 65/68](../app09-community-matched-native-2026-12-25.md), [Teamdocs 82/84](../app09-teamdocs-matched-native-2026-12-25.md); 171/171 business/effect oracles, six response semantic differences, not blanket AIP parity. QueryDSL actual variant and remaining matched corpus still separate.
