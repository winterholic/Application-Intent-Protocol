# Product capability batch 2 — 2027-01-02

## Exact outcome

Candidate `f1fc25ed670318efd04c46157608789664c59183`, tree `d699cd630666af4edf7c0c24d7b67480629e03b4`, current first-group main `c11fd16e873cf294a17a954f5e10f089326c2291`. Final integration adds only this consolidated evidence, current checklist progress and active package map. Exact production/test source unchanged.

- **Atomic create then compose:** a nested bundle uses a prior direct-created same-resource identity, no client round trip or fabricated ID. Creates, declared partial transitions, derived row creation and closing can settle in one transaction. Both typed SDKs retain strict handle/provenance/cardinality/receipt validation. Actual four managed/adopted PG × wire profiles prove late failure rollback, corrected same-key success, persisted related row identity, SQL/audit and restart replay. Standalone compose unchanged; MySQL explicitly refuses created-target compose.
- **Bounded cron catch-up:** explicit opt-in catches a bounded selected set of missed slots chronologically under the original per-slot key/admission; default still coalesces to latest. PG native admission/dedup and UTC/DST fold/gap/grace behavior verified. MySQL corresponding source and config are retained, live MySQL scheduler NOT_RUN.
- **First-party REST OpenAPI:** offline OpenAPI 3.1 generated from actual validated configured REST mappings and compiler facts, no separate manually synchronized API schema. Both wire modes, empty configuration, actual native REST/HTTP parity and strict scope/redaction verified. No new auth authority, provider call or deployment check.
- **Effective workload budgets:** actual static preflight reports typed effective default/explicit/null provenance for worker, RAG/model/integration/stream/OTLP numeric boundaries without secret, path, identity or provider data. Existing absent report shape and parser preserved. Static projection passes; synthetic full readiness is intentionally false due missing real workers/infrastructure prerequisites.
- **Compatibility inspection:** separate read-only `compat-inspect` uses existing eligibility gate and only publicly declared shared candidate operations, exact old/new fingerprints and fixed ineligibility reasons. No allow-list creation, manifest approval, runtime authorization or source material leak. Existing explicit compat-plan unchanged.

## Actual verification

Pinned locked CLI incremental build PASS (23.70s), immutable SHA256 `fb32b1e38667eeaff776a6c578c575a7aa6a19dc184036d1ccee3723afe64233`. Archive SHA256 `f50715e62a08707f90b5a1f10e50603ab1c0e1909d8dd073265636be915b3e2a`, archive `libfile_2d0664fc20ec8191b5c22dfd2b794e94`, actual raw `libfile_f5466070215c8191be265bc2837e4321`, exit0 `libfile_5bcf3b6248b88191a888641b912cbac5`, exact pins `libfile_d07e6428b0688191913ebc7475707e99`. Current npm SDK SHA256 `92952d7257ab46ec10ac18be5ff8d77fc390cd445d01c11f751ea1a040bdd318`, Python wheel `72d5173fcf4ccedd60e90fdcc137ff4cc8f9d8bfd1f9c8570920da4707d13dab` actually built/offline installed, source exact unchanged through final correction.

Exact final focused group **44/44 PASS**, zero failed/skipped, aggregate exits `libfile_eb7ecd475bdc81919a591baadc54f000`.

| Area | Actual outcome | Raw receipt |
| --- | --- | --- |
| Nested-created native PostgreSQL | 4/4 | `libfile_1d8b8523ef688191bc9670e1a9492759` |
| Installed SDK strict/receipt | 2/2 | `libfile_bc00006550808191a8421856346c09a9` |
| Compatibility public/scope/identity | 3/3 | `libfile_1cb98ad499e0819185398be178d60d5d` |
| Native PG scheduler and bounded UTC/DST controls | 15/15 | `libfile_6cc6c46676fc81919aa499431b69745f` |
| OpenAPI unit | 1/1 | `libfile_f6e975e363fc819184cfbb37d7ca409b` |
| OpenAPI/native HTTP both wires | 2/2 | `libfile_252b1cb4414c8191bdc754d8196f422e` |
| Effective workload preflight and redaction | 5/5 | `libfile_a0af3a43a2d08191a6bb217715c3ba32` |
| Scheduler config | 1/1 | `libfile_754fea08c3248191b2a7b5392e7ce541` |
| Composite receipt | 8/8 | `libfile_41a5614d6a48819183d50b9e5d6b2ba1` |
| Nested planner | 2/2 | `libfile_aab042cf73848191962dde19a0a91617` |
| MySQL explicit refusal planner | 1/1 | `libfile_c498888e51e48191913b26618826e181` |

Additional actual OpenAPI CLI empty/configured both wires `libfile_c9611771d0bc81918d5e76755d858f70`. Actual workload projection CLI assertions `libfile_b573b379247c8191b4bd5756c46c0d7b` (synthetic full readiness false due WORKERS_DIRECTORY_MISSING and INFRASTRUCTURE_CONFIG, not a readiness pass). PostgreSQL baseline/final residue0 `libfile_4e003cd438288191a4bf4620303766de`, clean stop `libfile_8c3abba776cc8191922d48c63682970d`. Canonical audit before correction verified 103 IDs, 183 edges, exact priority counts and 14 negative controls; PHI-03's RC-01 unmet dependency remains visible.

Initial actual failure preserved: native nested0/4 `libfile_2b666de6aec48191a0abab555f0d4b12`, direct raw `libfile_589c17f190108191bfcad26816d80604` showed server receipt validator expected targets.ids and correctly rolled back all SQL/keys/audits. Fixed only new created-target result provenance/count/actual target IDs before commit; no SDK relaxation. Test-only reserved JS parameter, sole Arc fixture mutation and static string lifetime fixes retained assertions. Final exact group passed.

## Product-standard status

DEFAULT-03, JOB-03, HTTP-06, SDK-04, AI-03 move to IN_PROGRESS based on partial actual product capability; ongoing LANG-03/DATA-06/BIZ-04/SDK-01/02 have additional evidence. No new DONE. General capability completion, required historical gates, full regression/RC, supported worker isolation, live MySQL where applicable, and independent AI/comparative benchmarks remain open. **RELEASE_BLOCKED**; no official release, tag, registry publish or production change.
