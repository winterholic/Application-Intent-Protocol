# G07 scenario-linked capability measurement — bounded review

Exact review main `79800b758e9bb0debb8df08228f45cf73778f93e`, tree `cc97fcab41d517d3c6ebb899acf6969b4ea12a8e`; all 3,010 tree entries returned, non-truncated. 37/126 was the measurement basis and remains unchanged by this candidate. The existing scope report validates the canonical 31 exact input pins and separates the 105 historical matrix IDs, 107 audit IDs, WBS 126 and formal PostgreSQL 19. G01's fixed 63f80f64 per-ID snapshot stays a review of its own commit; it is not a live execution claim. The G07 tool uses the current report for WBS states, dispositions, adapters and SDK, and the pinned G01 snapshot only for product/test location provenance. It refuses a missing, duplicate, relabeled or stale historical/current ID mapping.

Run from the actual repository (Node 24.24.0, no database, compilation, provider or worker):

```sh
node plan-docs/backend-capability/g07-capability-measurement.mjs > /tmp/g07-measurement.json
node --test plan-docs/backend-capability/*test.mjs
node plan-docs/backend-capability/checklist-progress.mjs --self-test
```

The candidate adds one read-only data report, one explicitly reviewed scenario/fixture linkage manifest, and a test suite. No existing canonical matrix, policy, WBS, product code or fixture has been edited. Twenty-two additional exact Git blob pins cover the six historical scenario headings, nine fixture units, actual runner, required names manifest, nine invocation sources, seven distinct definition files, and G01 source/test provenance. All 72 checked-in closure files were individually hashed against the exact current remote tree; no stale or missing file substituted. Runner declarations and literal scenario names are parsed from pinned source without executing the runner or fixtures. Every one of the 85 declared invocations matches the independent required scenario manifest and has explicitly reviewed capability IDs. All six historical scenarios have bounded thematic relevance links. These links are not execution assertions, feature acceptance, or a measured pass rate. Synthetic payment and known limitation-reproduction cases (e.g. old price-forgery acceptance) retain caveats. The 38 rows with no direct reviewed scenario link have individually stated reasons/next fixture gaps, and the tool fails closed if a row's link or explicit reason is removed, duplicated, overlaps or references an unknown ID. No fabricated linkage.

## Exclusive denominator

One category per 107 capability rows; only BOUNDED_EXECUTED rows map to a Level bucket. This is a *reviewed path shape* measurement. It does not mean the level is necessary/minimal for all workloads, or that the whole capability is implemented/supported.

| Exclusive bucket | Count |
|---|---:|
| Native only bounded path (L1) | 51 |
| Declarative/reusable spec highest observed bounded path (L2 or L3, no L4) | 23 |
| Extension highest observed bounded path (any L4) | 2 |
| Documented incomplete execution | 14 |
| Candidate/tool only | 4 |
| Explicitly excluded generic scope (unsupported at that scope) | 3 |
| Unverified | 10 |
| Total | 107 |

76 bounded executed = 51+23+2. Overlapping Level membership over all reviewed rows L1/L2/L3/L4 = 66/15/20/9; bounded-executed-only membership = 62/14/14/2. Do not sum overlapping counts as a denominator. Excluded generic scope differs from unverified or candidate and may have a bounded lower-level actual adapter path. Current canonical 107 dispositions remain 76/14/4/3/10; formal historical PostgreSQL support **19 = 11/7/1**, unchanged. Each row retains independent actual/documented adapter and SDK scope, current reviewed source pins and original linked historical V groups or independent scoped review paths. No V link or support claim is added. 

## Scenario links and independent validation

- 6 historical scenarios; 9 fixture units; 85 declared invocation names; 67 audit rows with historical relevance, 23 with fixture relevance, union 69 rows. All remaining 38 have distinct explicit gap reasons. Fixture invocation is intentionally labelled SOURCE_DECLARED_ONLY_NOT_EXECUTED_BY_REPORT; no live scenario test was run.
- Actual new report tests 20/20 passed (missing/duplicate IDs, unknown links, reassigned definition, corrupt source pin, literal vs required divergence, incorrect fixture pass claim, duplicate scenario sources or required unit names, unknown Level/disposition, explicit gap omissions/overlap, cross-view denominator reconciliation).
- Actual combined existing + new tests 46/46 passed and checklist self-tests 24/24 passed. Repeated actual JSON output byte-identical SHA256 `dd888026559ee856a965a3d648944278f7310a952199eadedbf407b0aa0d6583`. No product runtime, DB/provider/worker, cross-language performance, app productivity or 1.0 release verification.

G07's original work is ID-level product location/Level/adapter/SDK/evidence/status and scenario links; its acceptance is missing/duplicate ID detection and disjoint native/declarative/extension/unsupported denominators. This candidate supplies the reusable report and actual guard tests for that scoped automation. Root review may judge scoped G07 acceptance, not any broader G06 benchmark, APP10/APP11 or release support.

## Subsequent exact current-input verification

Root advanced the canonical WBS to 38/126 at `4447d8e538a8f791c246cbfed5acaabfa11c3f0e`, tree `bd7243c4784523ed099f30f9850a7cf911fb2efc` (3,015 entries, nontruncated). The report candidate itself remained byte-identical. All 73 checked-in closure pins matched the updated remote tree, including five changed/additional canonical report/checklist/receipt source files and all unchanged scenario and G01 pins. Re-ran the new test suite **20/20**, combined canonical + G07 **46/46**, checklist **24/24**, all exit 0. Repeated JSON SHA256 `4adfbee696afe22a32355795aeab4edf5438ead8afcd56189f6bff33e84c0e6c` byte-identical. The current WBS denominator reports **38/126** from the actual updated canonical source, while every measurement denominator and fixture/history/gap link remains identical. No hardcoded accepted-task total. The retained 79800b75 and 4447d8e5 results are two distinct exact review runs, not product runtime passes.

Durable both exact review runs archive libfile_be3f3af050e88191b7ec24d79c9da9cc (1,108,912 bytes, SHA-256 5c316006cdae5955b10368d0baca27c205d3fa9e5835c09b439e473e51f23f4b), ZIP integrity verified. Root stages acceptance against later docs-only main; report dynamically consumes canonical WBS.
