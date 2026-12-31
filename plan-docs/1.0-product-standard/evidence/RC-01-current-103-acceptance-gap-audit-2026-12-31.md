# RC-01 — current 103 acceptance routes and independent portable gate audit (2026-12-31)

Exact audited main `9b994bda1a83fc8c464f4cd1b24d7b4b4bedf6ea`, tree `57df876748e2a0739d5dbd4c99aa0546b17fb7b7`. This is an independent current-source review and execution checkpoint, not checklist acceptance. Read the canonical checklist, validation/release criteria, historical RC-01 crosswalk, current receipt inventory and selected scope receipts. Each of 103 canonical items has a single route and explicit residual; no new ID, priority or state. Evidence column describes bounded receipts (or historical/undemonstrated route), not automatic equivalence on current runtime. In particular, receipts for earlier SHAs need assertion-level dependency closure and independent acceptance before upgrading. Existing three PHI DONE marks are recorded, not independently reopened or promoted; PHI-03 depends on unfinished RC-01 and requires reconciliation.

## Actual current portable gate
Exact clean tracked archive from that Git tree, Node24, Python3 and pinned Rust/Cargo1.101 in existing local toolchain (no Cargo compile). 
- Repository `node tools/audit-product-standard.mjs --self-test --json`: zero errors, 10 controls pass, 103 current /126 historical; 73 P0/27 P1/3 P2; states DONE3, IN_PROGRESS19, BASELINE_REVIEW81. Log SHA256 cdbf941e4e02b334cbd9f2bebe21787bb3c91a288432ef80626858f7814fc1b4.
- `python3 -m unittest product.tests.test_release_candidate_required scripts.test_require_release_evidence -v`: 63/63 PASS, log bb0882892e374022f86571ae4a7b7cf44adeeed79a0bd6641840024409a2899d.
- `node --test product/tests/release-manifest.test.mjs product/tests/release-distribution-verify.test.mjs product/tests/release-gate-postgres-toolchain.test.mjs`: initial 18/21 with three actual entrypoint failures because pinned Cargo was absent from PATH, log93ca2436ba5862fe0517c4bb9a3220158239dd3cb6c2465989405f3a1ed4f236. Added existing official pinned toolchain path, no source/test changes; same exact tests21/21 PASS, log ae2a174f3e4f9efbb3ed257e3fbde08b0f6f032a7da0c56cc068e4300cddf186. These use local synthetic release artifacts/CLI stubs; no actual hosted RC, package publication, provider or database execution.
- Current formal debug package separately verified actual491/491 source bytes and nine artifact hashes, formal-only8 substantive byte parity; not release-profile/platform distribution.
- Current exact Git recursive inventory4497 tracked blobs, path matches129 personal-project and563 third-party labels, union692 (same lower bound; content scan/labels are not proof of code dependency or removal). Active original native/ORM/UI and MySQL Worker source-specific verification remains. Four redundant pure/native selectors retired only after independent correspondence; no weakening of required original independent semantic coverage.

## 103-item route and gap map
Evidence fragments refer to current repository receipts; "historical" does not mean implemented or accepted.

| ID | Priority | Canonical state | Bounded evidence route | Residual to acceptance |
| --- | --- | --- | --- | --- |
| PHI-01 | P0 | DONE | Existing DONE: PHI-01 document/all-area sampled audit | Keep independent value measurement separate; G1 no blanket pass |
| PHI-02 | P0 | DONE | Existing DONE: PHI-02 independent A/B comparison and preregistration | UX0–5 classifier is not successful product benchmark |
| PHI-03 | P0 | DONE | Existing DONE: PHI-03 closure disposition; RC-01 historical map | Dependency RC-01 still IN_PROGRESS; reconcile without promoting either |
| CLEAN-01 | P0 | IN_PROGRESS | CLEAN-01 baseline; RC current audit; latest tree path accounting | Full content/license inventory and active reference closure remain |
| CLEAN-02 | P0 | IN_PROGRESS | CLEAN-02 independent receipt/inspection/neutral domain receipts | Unreplaced personal/third-party fixtures and original assertions still active |
| CLEAN-03 | P0 | BASELINE_REVIEW | CLEAN-03 four selector replacements; current formal package exact 491 inputs | Original native, ORM/UI, MySQL Worker and PoC test dependencies remain |
| CLEAN-04 | P0 | BASELINE_REVIEW | CLEAN-04 historical-source boundaries; neutral DX docs | Complete content/license review, retained references/dependency provenance |
| ARCH-01 | P0 | IN_PROGRESS | ARCH-native-engine ownership and current linked CLI; formal package input inventory | All feature/import/alternate adapter closure and full release graph on candidate |
| ARCH-02 | P0 | IN_PROGRESS | ARCH-native-engine ownership; formal worker/catalog/SDK metadata owners | Responsibility overlap and actual all-feature regression/RC still open |
| ARCH-03 | P0 | BASELINE_REVIEW | HTTP-integration admission and shared native execution receipts | Cross-surface common authority/lifecycle/effect coverage; security review retained |
| ARCH-04 | P0 | BASELINE_REVIEW | ARCH-prototype/formal SDK compatibility provenance | PoC CLI and compatibility crates still retained; owner compatibility decision |
| ARCH-05 | P0 | IN_PROGRESS | ARCH-shared event/relational storage owners; native PG and MySQL store receipts | Independent adapter changes across actual providers/platforms |
| LANG-01 | P0 | IN_PROGRESS | LANG-AI five-form native + DX parcel exact 5-form checks | All supported rejection and live runtime equivalence beyond sampled forms |
| LANG-02 | P0 | BASELINE_REVIEW | SDK typed receipt and canonical generator receipts | Full server/SDK/worker shared types/errors, actual worker environment |
| LANG-03 | P0 | IN_PROGRESS | DATA broad native composition and five-form declaration checks | General partial override/conditional composition and all execution surfaces |
| LANG-04 | P1 | IN_PROGRESS | DX parcel and syntax card; local author-sidecar | Minimization study for ordinary variants, semantic duplication decisions |
| DEFAULT-01 | P0 | BASELINE_REVIEW | Effective config and DATA signed/defaults scoped receipts | Common DSL omission/null/merge/replace/inheritance beyond selected operational config |
| DEFAULT-02 | P0 | BASELINE_REVIEW | Existing job-group partial policies, effective config receipt | General named policy references across resource/action/job and runtime parity |
| DEFAULT-03 | P0 | BASELINE_REVIEW | Local preflight read-only and default/provider quota provenance | Complete selected effective origin view and actual provider redaction verification |
| DEFAULT-04 | P0 | BASELINE_REVIEW | Versioned operational default candidate, not released migration | Version selection, broader defaults and real old/new config behavior |
| DATA-01 | P0 | BASELINE_REVIEW | DATA broad ordinary native PG, signed Int/Decimal report receipts | Int64/Float/List/Record type decisions, storage and wire coverage |
| DATA-02 | P0 | IN_PROGRESS | Boolean/relation keyset, nullable cursor and broad PG native | All ordinary multi-hop combinations, policy and adapters |
| DATA-03 | P0 | BASELINE_REVIEW | Native Decimal/group/date/report range and typed sidecar | Full calculated conditional/group semantics, additional adapters/bounds |
| DATA-04 | P0 | BASELINE_REVIEW | Native internal default/copied create and managed composition | All applicable ingress/job/worker pathways with exact contract |
| DATA-05 | P0 | BASELINE_REVIEW | Reference description gap receipt and existing read/reference boundary | Public relation equality/ref-target semantics and authority decision |
| DATA-06 | P0 | BASELINE_REVIEW | Native kiln dispatch, broad DATA, compose range and receipt recovery | MySQL/current cross-adapter, comprehensive upsert/settlement paths |
| DATA-07 | P1 | BASELINE_REVIEW | Explicit DST/calendar and UTC report boundary native receipts | Timezone/policy/search language/ranking general declarations |
| DATA-08 | P1 | BASELINE_REVIEW | Native filtered/multiple target composition, partial receipt examples | Explicit partial success contract, mixed retries across adapters |
| AUTH-01 | P0 | BASELINE_REVIEW | Existing session lifecycle and first-party R03 gap design | JWT/session/API key/IdP full common principal proof; first-party PG ordinary gap |
| AUTH-02 | P0 | BASELINE_REVIEW | MySQL native session policy, reading-room subset | Actual first-party issuance on supported paths, browser/SDK and defaults parity |
| AUTH-03 | P0 | BASELINE_REVIEW | Credential/session and OAuth existing-surface receipts | General account lifecycle and recovery across supported providers |
| AUTH-04 | P0 | BASELINE_REVIEW | Historical crosswalk: machine auth previously external app | First-party API key/common provider decision and runtime proof |
| AUTH-05 | P0 | BASELINE_REVIEW | PostgreSQL OAuth no-job native and existing provider-policy receipt | Actual controlled IdP and all route principal semantics |
| SEC-01 | P0 | BASELINE_REVIEW | Prior generated identity and ordinary native rule receipts | Full independent all-ingress security assessment; not exercised here |
| SEC-02 | P0 | BASELINE_REVIEW | Existing stable-owner/object and session lifecycle receipts | Tenant and lifecycle parity across all surfaces; independent review |
| SEC-03 | P0 | BASELINE_REVIEW | Ordinary audit and HTTP admission native receipts | All applicable declared routes, budgets and concurrent rate-policy observation |
| SEC-04 | P1 | BASELINE_REVIEW | Existing privacy receipt parity and formal storage boundary | Actual provider/lifecycle verification and support boundaries |
| HTTP-01 | P0 | BASELINE_REVIEW | HTTP integration admission/evidence not first-party REST | Owner-approved native REST ingress design and actual equivalent operation mapping |
| HTTP-02 | P0 | BASELINE_REVIEW | HTTP SDK prefix and offline schema projection examples | Declared typed REST query/body/result/header/status across real server |
| HTTP-03 | P0 | BASELINE_REVIEW | Ordinary shared admission and integration policy receipts | All applicable routes/interactions; existing public security review |
| HTTP-04 | P0 | BASELINE_REVIEW | Historical async webhook baseline; existing durable evidence | Sync response selection and real controlled webhook/durable failures |
| HTTP-05 | P0 | BASELINE_REVIEW | Local raw object streaming evidence (not multipart) | First-party typed multipart contract with native package proof |
| HTTP-06 | P0 | BASELINE_REVIEW | Offline OpenAPI UUID/Decimal projection receipts | Native REST declaration and independent real client/wire agreement |
| HTTP-07 | P2 | BASELINE_REVIEW | Historical compatibility boundary only | Protocol adapter feasibility decision and explicit support scope |
| BIZ-01 | P0 | BASELINE_REVIEW | Native kiln composition; conditional semantics proposal | Ordinary conditional branch beyond extension/external, approved typed outcomes |
| BIZ-02 | P0 | BASELINE_REVIEW | Native bounded bulk/composition selected cases | General bounded iteration and partial failure semantics decision |
| BIZ-03 | P0 | BASELINE_REVIEW | Existing declarative predicates and DATA/BIZ native receipts | Single rule reused across read/write/job and typed business errors |
| BIZ-04 | P0 | BASELINE_REVIEW | Actual kiln atomicity, settlement and broad DATA | Unified cross-adapter transaction, retry and isolation on actual runtime |
| FLOW-01 | P0 | BASELINE_REVIEW | Native PG coordinator/store and failfast admission | Actual Worker/HTTP graph/wait/signal lifecycle across restart |
| FLOW-02 | P0 | BASELINE_REVIEW | Prior effect recovery/UNKNOWN store path receipts | Controlled real effect provider compensation and reconciliation |
| FLOW-03 | P1 | BASELINE_REVIEW | Historical workflow graph patterns only | Generic quorum/approval/reassignment/deadline expressed and live tested |
| FLOW-04 | P1 | BASELINE_REVIEW | No directly reviewed current independent complete evidence | In-flight definition compatibility/version migration decision and real replay |
| JOB-01 | P0 | BASELINE_REVIEW | Actual formal native PG job store; MySQL operator list scoped | Current real Worker/HTTP/SDK fairness/lease/cancel/restart and adapter coverage |
| JOB-02 | P0 | BASELINE_REVIEW | Native PG store and MySQL operator redrive receipts | Worker/provider uncertain effect retry semantics end-to-end |
| JOB-03 | P1 | BASELINE_REVIEW | Historical scheduler linkage; grouped default proposals | Actual cron timezone/misfire, multi-instance/restart and DST |
| JOB-04 | P1 | BASELINE_REVIEW | Historical soak and native store selected receipts | Current high-volume retention/cleanup/FD/memory actual soak |
| CACHE-01 | P1 | BASELINE_REVIEW | SDK cache receipt and historical server-cache exclusion | First-party server cache contract/scope decision distinct SDK cache |
| CACHE-02 | P1 | BASELINE_REVIEW | SDK cache parity only, not server provider | Real selected cache with DB mutation and version invalidation |
| CACHE-03 | P1 | BASELINE_REVIEW | SDK cache diagnostics/Decimal parity only | Server provider degradation, concurrent refresh/load/observability |
| RT-01 | P1 | BASELINE_REVIEW | Actual ordinary repair-board query subscriptions | Broader channel/room/tenant semantics and actual WS/browser support |
| RT-02 | P1 | BASELINE_REVIEW | Repair-board scoped stream proof; SDK lifecycle receipts | Actual event cursor persistence/reconnect/duplicates/restart |
| RT-03 | P1 | BASELINE_REVIEW | SDK operation stream lifecycle and prior native receipts | Actual slow consumers/backpressure/cancellation over supported providers |
| RT-04 | P1 | BASELINE_REVIEW | Ordinary repair-board query mutation proof | Job/file/subscription composite actual runtime and provider coverage |
| FILE-01 | P0 | BASELINE_REVIEW | Actual local raw object stable-owner and gallery PDF receipts | Formal pinned/latest native all lifecycle metadata/limits and SDK parity |
| FILE-02 | P0 | BASELINE_REVIEW | Local provider actual proof, other providers unverified | Actual external storage provider credentials/selection/error equivalence |
| FILE-03 | P1 | BASELINE_REVIEW | Local quota/stable owner native proof only | Scan/cleanup/partial failures and actual provider environment |
| INT-01 | P0 | BASELINE_REVIEW | Shared outbound integration admission receipt | Actual heterogeneous providers and switch equivalence |
| INT-02 | P0 | BASELINE_REVIEW | Existing durable/settlement receipts and outbound admission | Actual controlled provider uncertain effect, cancellation and retry |
| INT-03 | P1 | BASELINE_REVIEW | Historical SMTP/payment adapter evidence routing only | Actual selected notification/payment providers without external app workaround |
| INT-04 | P1 | BASELINE_REVIEW | Existing broker/model/secret boundaries and old provider receipts | Actual representative provider credentials/toolchain/budget failures |
| INT-05 | P2 | BASELINE_REVIEW | Architecture adapter boundary notes, no direct complete evidence | Independent new provider integration without core modification |
| EXT-01 | P0 | BASELINE_REVIEW | Formal worker artifact ownership and SDK typed ABI fragments | Actual real worker/HTTP/SDK native scope including all declared capabilities |
| EXT-02 | P0 | BASELINE_REVIEW | Prior isolation environment unavailable, real Worker startup fails closed | Actual supported Linux/macOS isolation lifecycle; no bypass |
| EXT-03 | P1 | BASELINE_REVIEW | Historical extension performance receipts only | Current measured latency/memory/cancel and isolation safe performance decision |
| EXT-04 | P1 | BASELINE_REVIEW | Actual formal package SDK/toolchain proof; module ownership | Real Worker clean dependencies, ABI upgrade and durable old/new module |
| SDK-01 | P0 | IN_PROGRESS | Native generated Int/Decimal/range fixes and sidecar typed request | Time/Url/omittable defaults and all generated server binding inputs; compose track active |
| SDK-02 | P0 | IN_PROGRESS | Actual TS/Python broad DATA, receipt and aggregate parity | Remaining job/file/event/stream real cross-adapter cases |
| SDK-03 | P0 | IN_PROGRESS | Current linked output36/36, golden182 corpus preserved | Actual upgrade/replay compatibility and any approved public additions |
| SDK-04 | P1 | BASELINE_REVIEW | SDK compatibility catalog controlled fixture only | Two actual versions simultaneously against live service and policy decision |
| AI-01 | P0 | BASELINE_REVIEW | Actual local aggregate catalog and sidecar; neutral calibration example | Complete machine-readable support/defaults/infra and independent agent use |
| AI-02 | P0 | BASELINE_REVIEW | Five-form repair diagnostics, stdin explicit local explain | Independent agent repair across broad errors/real runtime |
| AI-03 | P1 | BASELINE_REVIEW | Actual local write/read/explain sidecar, prior diff parity | Real compatibility/deployment and cost/authorization semantics, no execution claim |
| AI-04 | P0 | BASELINE_REVIEW | BENCH exploratory/author-loop receipts only | Independent multi-model repeated fixed tasks raw evidence |
| DX-01 | P0 | IN_PROGRESS | Actual debug package installed npm SDK; stage startup prior PG scoped | Clean independent first service with approved first-party auth, exact installed Python package |
| DX-02 | P1 | BASELINE_REVIEW | Existing seed/fixture tooling and cookbook lock/accounting | Developer-only time/reset/seed contract plus production rejection assessment |
| DX-03 | P0 | IN_PROGRESS | Actual parcel/neutral author workflow and documentation tests | All support/spec/code examples and cross-platform current docs verification |
| DX-04 | P1 | BASELINE_REVIEW | Actual parcel and calibration author examples | Independent user basic→override→composition→extension across representative requirements |
| OPS-01 | P0 | BASELINE_REVIEW | Deploy preflight/admission and default effective config receipts | Real clean deployed supported environment plus all adapter readiness |
| OPS-02 | P1 | BASELINE_REVIEW | Actual independent import/allocator, external adoption and typed migration receipts | Large interrupted backfill, restoration and supported adapter parity |
| OPS-03 | P1 | BASELINE_REVIEW | Ordinary operator audit and recent MySQL job-list receipt | Current live fault observation/recovery across runtime/providing components |
| OPS-04 | P0 | BASELINE_REVIEW | Current actual debug full/formal package 491/491, installed npm artifact prior same bytes | Release-profile, actual Python current, platform archives, upgrade/rollback/provenance |
| OPS-05 | P1 | BASELINE_REVIEW | Pinned Linux native scoped; actual MySQL store; MariaDB snapshot gap | Actual supported macOS/Linux full deployment, TLS/Worker and designated DB matrix |
| OPS-06 | P2 | BASELINE_REVIEW | SDK support matrix accounting and MySQL experimental scoped runs | Owner decisions and Windows/extra DB/platform full tests |
| BENCH-01 | P0 | IN_PROGRESS | Independent public packet and preregistration; S08 comparator | All10 domains completed with held-back cases and independently verified references |
| BENCH-02 | P0 | IN_PROGRESS | Exploratory S04/S06/S08, selected actual native fixtures not experiment | Actual registered native/integration experiments official installed product |
| BENCH-03 | P0 | BASELINE_REVIEW | Prior observational comparison; no approved full comparator | Actual fair Spring/FastAPI/NestJS matching environment/model/requirements |
| BENCH-04 | P0 | IN_PROGRESS | Preparation accounting controls and exploratory trace receipts | Raw timed/token/code/UX data under fixed fair experiment, independent interpretation |
| BENCH-05 | P0 | IN_PROGRESS | Preregistered holdout accounting, no approved execution | Unseen requirement holdout after product change, repeated regression |
| RC-01 | P0 | IN_PROGRESS | Actual current 103/126 structural 10 controls, this route/gap pass | Full assertion-level source/runtime evidence review across all IDs; PHI dependency reconciliation |
| RC-02 | P0 | BASELINE_REVIEW | Actual current release-policy63 and portable21; current scoped runtime/package | Hosted exact SHA mandatory workflows and all local stages, legacy coverage retained |
| RC-03 | P0 | BASELINE_REVIEW | Historical190min PG soak only, current selected recovery | Exact latest current long-soak load/fault equivalence and new behavior |
| RC-04 | P0 | BASELINE_REVIEW | Current debug package formal byte parity, old same-tar installed SDK | Complete release profile/platform/installed TS/Python and upgrade/rollback/support |
| RC-05 | P0 | BASELINE_REVIEW | Canonical G1–G9 RELEASE_BLOCKED, no owner approval | All mandatory P0 and G gates, separate package name/publication/owner decision |

## Work order and release boundary
1. Feasible now: ordinary DATA/SDK/DEFAULT and author experience vertical improvements with actual current DB/SDK and contract unchanged. SDK-01 known Time/Url/default omission sidecar work is separately owned, and remains a partial direct-create improvement until independently accepted. Exact current package and portable policy above de-risk tooling, not product gate.
2. Next ordinary product-value proofs: actual installed both-language consumers, general execution semantics of ordinary conditional composition and default omission, current cross-adapter ordinary DATA and real two-client compatibility only under existing/resolved contracts. Avoid adding fixtures that merely duplicate already covered assertions.
3. Founder decisions: general storage type/wire expansion, named first-party REST/multipart/response and workflow/BIZ/authorization/public contract changes, PoC/API compatibility, package names/support. No automatic completion via external app or extension.
4. Environmental gates: actual managed Worker isolation, external provider credentials, MySQL/MariaDB designated release matrix, Mac/Windows hardware and complete hosted candidate/soak. Keep original required source-specific native/ORM/UI and MySQL Worker gates until equivalent actual proof. No hosted dispatch, publish, tag or official release here.
5. G1–G9 and RELEASE_BLOCKED unchanged; existing canonical 70 P0 not DONE cannot be treated as accepted. This route map records residual conditions, not a progress percentage or full assertion-level acceptance review.
