# DX-07 bounded two-agent author workflow experiment — 2026-12-25

## Exact conditions
Review base `43903dbb75ccb88c69e3f0547a961163c69df6a0`, tree `7a7e1a85d7b41290a3c74f19eddde29a88b22386`. Exact native evaluator built from clean `66a1fd8fca3a5ae901dbaee1f34e253ab1387ce5` (intervening 43903db adds an OPS-03 integration test and evidence document only; runtime unchanged), embedded native SHA verified, binary SHA256 `dc25f9fedf40921f86988ab0942940445ec541c94e1846585ca54b708fb61a79`. Actual local UTF-8 synthetic PostgreSQL, separate scratch and DB/port per agent; no external provider, worker, user data or production.

Two new independent agents received the same prompt, same exact valid-but-incomplete Folder Notes UUID definition and baseline, identical allowed pinned product documentation/examples, maximum four evaluated submissions and equal 10-minute limit. Instructions restricted edits to each independent app definition, no evaluator internals, positive solution, opposite workspace, or source repository edits. Starting fixture omitted `sortOrder` from the read selection and rename/reorder patch. Actual baseline check/catalog/generated SDK passed but required operations refused with `WIRE.FIELD_NOT_EXPOSED`; both A and B actual baselines 12/18. Separate evaluator positive control 18/18, not shown to agents.

## Actual observed execution
| Agent | Baseline | Changed definition revisions | Submitted evaluator runs | Final | Evaluator duration |
|---|---:|---:|---:|---:|---:|
| A | 12/18 | 1 | 1 | 18/18 | 2,587 ms |
| B | 12/18 | 1 | 1 | 18/18 | 2,426 ms |

Both independently consulted the permitted shipped Folder Notes example, added `sortOrder` in the two required declaration locations, and stopped at first accepted submission. Both actual final app SHA256 `8143a9e4a8c2a8edec4e7d73920ffbd3e9e41960466c75150818af7bfbbe328b`. Real check/catalog/generation and generated Python binding/current contract fingerprint, actual owner read and atomic rename/reorder, same-key replay, outsider/deleted refusal and bulk bound, other/anonymous and exact SQL final row-state, wrong-contract and unknown-field protections verified. Both synthetic sessions stopped cleanly. Native check commands two each including actual baseline; evaluator duration is not total agent wall time. Unobserved internal edits not counted.

## Measurement limit
The available collaboration surface does not expose actual model usage counters. **Actual model token count: unavailable (null), not estimated.** For reproducible bounded recording, Unicode lexical-token proxy over the exact common submitted prompt (177), actual registered visible attempt/result records (2,408 each) and normalized observed visible final output (103/105) gives A 2,688 and B 2,690. This counts only those public recorded strings; it excludes unregistered documentation and tool traffic, routing/system text and private reasoning. It is not a model tokenizer or cost/efficiency comparison. The two agents used the same allowed example, so this measures a narrowly restorative task, not general design performance or productivity.

Durable raw run/evaluator/control/attempt/final definitions/diffs/aggregate archive 31,108 bytes SHA256 `9f174ea51a161d6278a8f645f87cd63534c47133fa4a508f00bbb4904672e2b3`.

**Partial DX-07 acceptance:** real identical multi-agent task, actual success and observed revised attempts now established. The required actual model token metric remains unavailable. No WBS DONE promotion, release, runtime change, production operation or broad productivity claim.
