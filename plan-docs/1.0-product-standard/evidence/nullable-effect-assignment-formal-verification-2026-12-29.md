# Nullable effect assignment verification (formal)

2026-12-29. Existing documented nullable assignments: compiler type parity for explicit null in ordinary create/update effect value positions. Existing nullable direct assignment remains unchanged; required fields and match/delete predicates remain unchanged. No parser or execution-path change.

- Exact scoped source candidate `14955df5eff2cec2cafbb6a626ca649bd849914a` with 144 Git blobs independently matched (exact root lock preserved; scoped offline resolved registry tuples all match product root lock, old isolated lock not executed).
- PostgreSQL 17.12 isolated disposable fixture, Rust 1.98.1 cached compiler. Baseline restored only exact original sema: 1/3 pass, 2 fail with real six nullable Text/Int/Ref assignment mismatches. Positive dynamic/omitted native controls pass before literal failure. Corrected new tests 3/3.
- 27/27 existing semantic tests on five targeted test binaries. Native targeted 3/3 (including two real native prior controls, explicit null native effects, both ID wires, repeat/rollback, five definition forms).
- Actual native persistence, both wires, direct/bundle/compose repeat and rollback; no production data or application deployment. Five authoring forms verified from compiler tests.
- Raw archived evidence: libfile_3b14ebcf6e008191a24ea1ad9e66a275; SHA256 `0a29053999487c66014efab1f91754d18a4b5c3ea94cccef5af2b135810639a1`. Full pinned Rust/hosted RC/MySQL/Worker not run; no release or checklist closure implied.
