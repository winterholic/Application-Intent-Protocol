# SDK-02 / AI-01 / DX-03 — public declaration admission and execution queue, 2026-12-30

Base `132a8d8c7153dbe54b73741790c64968cfa00433`; execution queue candidate `c1b26b1a26b046a8f8c21a0f96e8b0b132b7dd96`; SDK candidate `fff28f83e0deca1ece7c18f85730b2efb756a301`. Scope is incremental implementation, not task acceptance.

## Product SDK

- TS and Python validate operation-level public-declaration schema constraints consistently: lifetime/effect, positive safe integer deadline, dependency members, stream frame/byte limits, durable-only priority/workflow, access kinds, and operation member boundary.
- Missing wire retains legacy compatibility; explicit null does not. Refusal envelopes retain their error code. The TS standalone fetch normalizes its deployment prefix, includes SDK identity, validates pin and response limit before I/O, and refuses a redirected response. Python catalog acquisition observes existing session generation fencing before and after its request.
- No wire schema version, fingerprint calculation, server authorization, release support classification or persistence format changes. Nested resource, workflow and scalar validation is not claimed to be full schema validation.

## Evidence

- Execution queue: exact pure function exercised against twelve controls and the 103 checklist rows and dependency graph from the fixed base in a JS isolate. 70 open P0, 100 non-DONE; PHI-03's outstanding RC-01 prerequisite surfaced without changing either status. The CLI's structural audit process and repository Node test entrypoint are not exercised in a clone here.
- SDK: 33 operation-shape cases run through isolated transcriptions of the changed JS/Python helpers using Node 22.16.0 and Python 3.13.5; all expected classifications and cross-language comparisons passed. Two strict fingerprint controls passed. The repository cross-language corpus, existing fetch unit tests and reentrant Python session regression are added to the portable/full verification paths but not executed from the complete checkout here.
- GitHub DNS is unavailable in the execution sandbox and cargo/rustc are absent. No real AIP server, PostgreSQL, installed SDK, recursive schema conformance, full workspace build, hosted Actions or independent review was executed. Exact candidate source is in Git; isolated checks do not substitute for native SDK/RC verification.

Next: run the portable suite and the Python declaration suite on a complete checkout; run the real CLI public schema and TS/Python service parity tests on both wires. Preserve failures and fix regressions before acceptance. No status promotion, G6 claim, or release authorization.