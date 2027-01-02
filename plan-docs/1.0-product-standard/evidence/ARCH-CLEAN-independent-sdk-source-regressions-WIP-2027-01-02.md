# ARCH-01/02 and CLEAN-03 — independent formal SDK source regression ownership

Exact source base fdb1e83a1f21cd24fd5210669ec2b8c9aa986fc7, tree a8b5475ccc5560226c25c706b071003ded432f19. This is a substantive verification dependency inversion, not production API rename or weakened tests. The default portable/full Node verification previously directly selected 17 source-local regression files inside the historical Spike transport tree, even though every imported implementation there was already only a re-export of the actual formal product SDK. Formal product SDK tests now own these unchanged assertions and directly import the actual modules. The historical entrypoints delegate to the formal suite; the product suite no longer imports historical tests, wrappers or generated bindings.

- 17 modules, 225 literal `test(` source occurrences (not an execution count), every original test source recovered byte-for-byte by reversing only the exact relative import/fixture path substitutions. Four neutral JSON parity fixture paths resolve to existing product test fixtures; no fixture duplication or business code copied. Built-in Node imports only. Old entrypoints preserve original standalone command names and single implementation ownership. Current Verify selector replaces exactly those 17 path lines; the fast/privacy/wire entrypoints, contract preflight, focused recovery, ops parity/strict compile, worker-event workflow and SDK parity-matrix proof pointers also select the corresponding formal definitions. Only moved test path strings change, preserving all other selectors, job IDs, modes, proof fragments, toolchain, workflow, failure and release rules. Historical measured command receipts still point at the actual historical command and its working forwarder. Structural guard checks exact membership once and absence of old direct selector; requires one-line historical forwarders and product-owned imports.
- Nine historical/app-shaped tests deliberately not transferred: cache, lifetime, hardening, session, recovery, unsettled-codes, jobs, aggregate, job-cache. The last two contain original application-shaped synthetic aggregate and job dependency labels; retain these exact old gates. The original cache fixture contains application-derived dependency labels; no blind rename or transfer into formal product test ownership. Future independent technical design comparison is required. Existing generated ABI/PoC tests and Python Spike job/frame fixtures remain required.
- Before/after proof still needed: actual original 17 suite on exact parent (all test identities, statuses and skips), candidate 17 exact formal selection, historical 17 forwarder commands, isolated formal source-only copy with NO historical tree, complete portable Node/Python and existing structural gate with all retained selectors. Record actual raw logs and unchanged executable product/source package closure. Test names/definitions are not execution evidence. Independent actual results are appended below.

## Exact source ownership mapping

| Previous historical test owner | Old Git blob | New formal owner |
|---|---|---|
| `spikes/spike-v6-transport/client/wire-json.test.ts` | `f2a5c907b6a297ead6b795c43c211ea66e2c2f2f` | `product/tests/sdk-source/wire-json.test.ts` |
| `spikes/spike-v6-transport/client/json-validation.test.ts` | `06bbbe08334471c6491612da97f6104e8499db7f` | `product/tests/sdk-source/json-validation.test.ts` |
| `spikes/spike-v6-transport/client/websocket.test.ts` | `450e57b9e43e32deacda2a6981682ebbce00fea5` | `product/tests/sdk-source/websocket.test.ts` |
| `spikes/spike-v6-transport/client/grouped-report.test.ts` | `6948af76637b48400f526e8bb30771b57d39c515` | `product/tests/sdk-source/grouped-report.test.ts` |
| `spikes/spike-v6-transport/client/window.test.ts` | `445d8b2f1e2e59b5deaec92b8951360d58d3a0df` | `product/tests/sdk-source/window.test.ts` |
| `spikes/spike-v6-transport/client/request-id.test.ts` | `c56fa23f5fe9dfecfb218220b6b6d99bc13bcad1` | `product/tests/sdk-source/request-id.test.ts` |
| `spikes/spike-v6-transport/client/read-sse-refusal.test.ts` | `f695848bf388ddfccdb8b3896530517387bf80b6` | `product/tests/sdk-source/read-sse-refusal.test.ts` |
| `spikes/spike-v6-transport/client/query-websocket.test.ts` | `30cb3188de2e971ca817b8c8f105d03c1a6ca7d4` | `product/tests/sdk-source/query-websocket.test.ts` |
| `spikes/spike-v6-transport/client/operation-stream.test.ts` | `e292ef5b035e358197a1a11a79dddc7616a835e9` | `product/tests/sdk-source/operation-stream.test.ts` |
| `spikes/spike-v6-transport/client/scalar-validation.test.ts` | `764052a5586140ce72acd1eba4f630fe56c14847` | `product/tests/sdk-source/scalar-validation.test.ts` |
| `spikes/spike-v6-transport/client/traverse-many.test.ts` | `1b555228253d113c10a2f5a33f1c5d4d73f2bd62` | `product/tests/sdk-source/traverse-many.test.ts` |
| `spikes/spike-v6-transport/client/status-wait.test.ts` | `51521dd46a7338804440a36ab4bd8b09854d1f62` | `product/tests/sdk-source/status-wait.test.ts` |
| `spikes/spike-v6-transport/client/privacy.test.ts` | `22ef725592165c31d8d2af4598e80b95abc516dd` | `product/tests/sdk-source/privacy.test.ts` |
| `spikes/spike-v6-transport/client/rag.test.ts` | `58e3a242756e7d0e34bfc7b06951a185f2797e72` | `product/tests/sdk-source/rag.test.ts` |
| `spikes/spike-v6-transport/client/infrastructure.test.ts` | `2279e5c61c16945d3b2b59167c2a75822637a5a5` | `product/tests/sdk-source/infrastructure.test.ts` |
| `spikes/spike-v6-transport/client/declarations.test.ts` | `4c3550a1ea659c9497def2c37ff8a6de3a6dcdbd` | `product/tests/sdk-source/declarations.test.ts` |
| `spikes/spike-v6-transport/client/operations.test.ts` | `4d04a8baf52f4d840727ae97cc4dce4245641324` | `product/tests/sdk-source/operations.test.ts` |

## Remaining project/architecture boundary inventory (exact path census, content scope distinct)

Parent tree 5,596 entries, 4,907 tracked blobs, 693 filename/path matches to the five user-specified project labels. This is an exhaustive literal path classification, not a new exhaustive content/binary/license assertion; prior exact content census and all subsequent proof are retained, and updated exact tracked content inventory/actual graph are still required for CLEAN-01/ARCH-01 acceptance.

| Boundary | Current path-matched blobs | Ownership / unresolved dependency |
|---|---:|---|
| FaceReview overlay porting | 34 | Full Verify 8 explicit adapter tests, actual pinned browser/provider/Worker/UI journeys and historical overlay apply scripts; neutral intake/observation/workshop/conservation generic proof exists but not application UI parity. Keep active code until appropriate generic/product vs historical gate separation is proved. |
| FaceReview product fixtures | 61 | MySQL fixture+auth extension declarations, seed/default/reference/oracle and worker code. Some extension tests are discovered by glob. Direct personal source retirement only after exact caller and actual equivalent tests. |
| FaceReview remaining product tests/script | 15 | Browser and E2E harness, write deployment/receipt and failure checks; CL-AUTH/local ownership untouched. |
| CLI and PG tests/goldens | 13 | Ariari PoC-runtime feature or MySQL-specific tests, historical goldens; actual default formal Rust engine path aliases separate from these test lanes. Existing feature-gated compilation/required conformance kept. |
| Ariari example | 1 | Historical .aipoc PoC and frozen compiler/native expectations; not formal support. Keep until actual independent compatibility replacement. |
| FlaskBB porting | 515 | Current required workflow uses upstream ORM, source import/UI, historical installer-specific case, pointer/date/order compatibility and residual HTTP paths. Neutral receipt/depot/assay/pointer tests already conserve many generic runtime invariants, but exact upstream semantics remain unproven for removal. |
| Infisical porting and tools | 38 | Separate historical inventory/oracle and porting sources; confirmed repository tool discovery includes its inventory test. No deletion without exact source/CI and license review. |
| Historical plan docs | 14 | Path-labeled evidence, not current product support. Earlier 25 dormant files already retired after actual guard/closure proof. Remaining source-derived .aip/golden evidence and technical pin links remain until independent conservation. |
| Historical named workflows | 2 | Required FlaskBB historical validation, preserve actual exact stage results and no automatic CI/release change. |

This package reduces a genuine default verification source dependency and removes duplicate test ownership; it does not delete an active app-specific validation gate or claim all project files purified. Current canonical 103 status and local owner claims unchanged. Product AUTH, DEFAULT/BIZ, public REST/workflow, runtime code and release boundaries untouched. No hosted RC and no release claim.

## Independent actual execution — 2027-01-02

Exact candidate `f43ddbd713b7244ba62d984b991af46bc115055b`, tree `06ff1bbb3f381ea2af6432d8df5d0d3f0f0a1cbb`. Actual original 17, direct formal 17, historical standalone forwarder 17, and isolated formal SDK + 17 tests + four already-existing fixtures with NO Spike tree each **250/250 PASS**, zero fail/skip. All 250 actual nested test identities, status and order equal across all four independent processes. Existing structural Rust lint gate18/18, SDK parity matrix+wire46/46 and contract preflight unit10/10 passed. Full unfiltered portable **899/899 PASS** (620 Node + 8 + 16 + 255 Python; includes new preexisting local SDK account tests in baseline parent; count increase does not measure this ownership inversion). Exact candidate clean after execution. Raw independent archive SHA256 `a0137d9c461c1ea7dbbcae4fac6dd3c4bdcfee639eba219ec8550d973daf5133`.

Reanchored on current `6d29665efd1f60580c12b3fae42e348207b9f698`: intervening local authentication and WP1/WP2 source paths are disjoint from all 44 original candidate paths; no local changes are overwritten. Results pinned to exact prior SDK test ownership candidate and not claimed as full latest Rust/RC verification. Nine historical app-shaped tests remain open for independent neutral redesign. Existing required historical, browser, Worker and live MySQL gates remain; no release.
