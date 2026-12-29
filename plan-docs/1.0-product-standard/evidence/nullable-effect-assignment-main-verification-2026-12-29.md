# Nullable effect assignment verification (main)

2026-12-29. Existing documented nullable assignments: compiler type parity for explicit null in ordinary create/update effect value positions. Existing nullable direct assignment remains unchanged; required fields and match/delete predicates remain unchanged. No parser or execution-path change.

- Exact scoped source candidate `c4bc09cf75a956ecb8fb163764ac15480ee4fd01` with 121 Git blobs independently matched (exact root lock preserved; scoped offline resolved registry tuples all match product root lock, old isolated lock not executed).
- PostgreSQL 17.12 isolated disposable fixture, Rust 1.98.1 cached compiler. Baseline restored only exact original sema: 1/3 pass, 2 fail with real six nullable Text/Int/Ref assignment mismatches. Positive dynamic/omitted native controls pass before literal failure. Corrected new tests 3/3.
- 7/7 actual linked tests including 3 new and 4 prior native bounded update/latest/general nullable/projection controls.
- Actual native persistence, both wires, direct/bundle/compose repeat and rollback; no production data or application deployment. Five authoring forms verified from compiler tests.
- Raw archived evidence: libfile_3b2128483dfc8191909b32f289af1fcf; SHA256 `f722e6bfd6663b5c443c4ad31214f9284add674d3b14df049a64785d106ead6f`. Full pinned Rust/hosted RC/MySQL/Worker not run; no release or checklist closure implied.
