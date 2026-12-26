# OPS06 / JOB — conservative cache handling after malformed typed mutation receipt

Reviewed exact main `e89bd9be0090ceae10d37a003fd40d6d4b0528c0`. The documented managed mutation cache policy conservatively invalidates cached reads for uncertain/malformed mutation responses while preserving valid nonterminal receipts. Raw job transport previously preserved cache on a recognized nonterminal state even when subsequent generated typed receipt validation rejected the run identity, operation or attempt. This could leave a stale read cache after a dispatched mutation whose effect was uncertain.

The narrow shared internal classifier preserves the prior raw state semantics and is used by the generated typed enqueue/cancel receipt validation. A malformed otherwise cache-preserving nonterminal receipt invalidates the same live session's read cache when typed validation fails. A captured existing scope signal prevents invalidating a replacement session. Existing raw terminal/unknown/conflicting state invalidation is unchanged and not duplicated; valid nonterminal results, input preflight, unknown effects, typed errors, idempotency and mutation dispatch/retry behavior are preserved. No new public callback/export or managed capability is exposed.

Actual original generated SDK reproduction: six enqueue/cancel malformed nonterminal cases retained cache after typed error; independently reproduced red with the new grouped regression methods (two of three fail, one passes). Candidate exact source:
- transport `f9141744f729ee6702f370f8f28599beb9ff477a`
- jobs `c91d7d560f8b28f0005f785a747654fc69a70d9c`
- typed `75d2ad703e6516ac764781ff2e70cb11f86a9a43`
- jobs test `24c10248bd96d24d418803c8aed6df4f44e97926`

Actual final shared classifier and typed cache logic: relevant jobs/cache suite 60/60 (includes three new grouped tests), independently repeated, and full selected 32-path TS portable suite 384/384, zero failures/skips. Existing ordinary QUEUED/RUNNING/CANCEL_REQUESTED, terminal/unknown/conflicting-state exactly-once invalidation, preflight no dispatch, same-principal old-scope response isolation and different-actor ScopeConflict were exercised with direct SDK controlled transports. Strict TypeScript 7.0.2 declaration emit at product entrypoint passed; initial PATH missing tsc preserved, recovered with existing local binary, no installation. Exact current focused source pins matched remote.

Archive `libfile_c305504a29188191802a769f030ecb45`, SHA-256 `03a11dd9b80a8238d44c710e3cf062e295480a78c2265b0c4d2756bb3a57492a` contains exact compiled candidate source, test, transform and raw baseline/green/full/strict logs. No actual managed worker/provider/native history or release gate is proven. OPS06/JOB residual remains open for actual managed acceptance. No WBS change.
