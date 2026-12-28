# G-02 exact current portable SDK and fixture regression

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Exact current main 709bb0587009fe2cc9f12fa7a89e70ee4713b105 after isolated rustfmt repair (production bytes unchanged). Verified 32 exact Git blobs: 18 SDK runtime closure sources whose current lineage and blob pins independently verified in the immediately prior OPS06 actual native SDK proof, eight exact current TS test files, six exact current Python/JS tests and imported fixture files. Node 24.24.0 and Python 3.12.16. Current changed tests and common runtime control files, not all test suites or current latest native binary build.

- Actual Node --test operations, request-id, hardening, recovery, read-sse-refusal, query-websocket, session, json-validation: 86/86 passed, zero failure/skip. Existing portable fixture and loopback tests, not production providers or managed workers.
- Exact actual Node data.test.mjs: 8/8 passed; exact Python test_data.py: 8/8 passed. Deterministic capability doubles and intercepted process exits, same payload/stable keys, error boundaries, not live worker durability/journal recovery.
- Exact Python historical application evidence (retired; not current proof) mail job tests: 11/11 passed. Fake ctx outbound call, stable key, payload and provider status handling; no email sent, real provider delivery, or actual worker.
- 113 actual portable cases across these separate named suites. Previous actual native formatted integration module18/18 separate. Archive 144,836 bytes SHA256 05afb02b8e58186f99b63dd5c8b43151fe1a93ba14cf330cf47575595cddca30 contains exact sources, Git pin manifest and raw logs.

No new product semantics, current full Cargo/build/Clippy or managed runtime CI, no WBS DONE or release change. G-02 remains IN_PROGRESS.
