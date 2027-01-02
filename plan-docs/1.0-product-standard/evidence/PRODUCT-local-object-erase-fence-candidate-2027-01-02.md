# FILE-02 / SEC-14 — local owner object erase under the existing quota lock (source candidate)

Baseline `344f536c2403ff2d59e202ff77d79a00198e6864`. Private implementation checkpoint only; formatter, compile, filesystem/PG tests and product acceptance NOT_RUN. No canonical checklist promotion.

## Concrete gap and repair

Local uploads already hold the namespace's nonblocking quota lock through staging and atomic rename. `LocalStore::erase_owner` enumerated entries before acquiring this lock for individual deletions. A staging directory could be renamed to its final UUID after enumeration and before the per-entry lock; unlinking the remembered but now-missing staging path succeeds, and the sweep could report success while the final object remained. Also, upload reclaim required an exact generated lowercase RFC v4 stage name, but erase treated any `.stage-*` path as its own. A normal key parser accepts case-normalized UUID text; an uppercase physical directory could be remembered as its lowercase alias and silently skipped.

Acquire the same owner quota lock before enumeration and keep it through the entire sweep. Use a private lock-held deletion routine for both ordinary lock-owning delete and erase, without recursive lock or extra blocking. Active uploads retain existing Capacity refusal. Classify the full list before destructive steps, share the exact staging validator with upload reclaim, refuse noncanonical physical UUID aliases, and fsync the namespace before reporting success (including stage-only sweeps). No public ObjectKey parsing, provider, authorization, wire, schema, or configuration change. The lock protects this namespace sweep and concurrent service mutations; filesystem I/O failure can still leave partial work for idempotent retry, not a multi-file rollback. Trusted storage root and existing no-follow path rules remain.

The existing privacy `erase_objects` maps local store failure to `WIRE.ERASE_OBJECTS_FAILED`, and the per-target receipt stays FAILED; a retry only processes targets not DONE. The new actual PG test source holds an already-admitted staged upload during the erase and verifies FAILED receipt, then finishes it locally and verifies both objects erased by retry. This does not authorize a new HTTP upload after account closure.

## Separate unresolved whole-erase boundary

`product/OPERATIONS.md` has said the account becomes CLOSED immediately on request. On the baseline, `privacy::request_erase` only creates the request/target records; `erase_targets` places account last and `run_erase` revokes principals on that target. Thus even a correctly serialized local sweep does not prove new writes are forbidden after its lock releases and before account closure. No account ordering, principal issuance or auth behavior is changed here. The docs identify the existing mismatch; whole-erase quiescence and completion receipt under concurrent new writes remain an acceptance blocker, not a claim of this local repair.

## UX and targeted regression source (NOT_RUN)

UX0/UX1: application uses the same operator/user erase and retry contract while a local upload is being committed, without app-owned coordination or manually discovering missing bytes. Same failure code/retry semantics; no work shifted to an external gateway. Other owners untouched. No claims about S3/GCS erase, actual filesystem crash recovery beyond fsync/retained tests, full privacy acceptance or release.

- `cargo test --locked -p aip-execution --lib local_erase_race_tests`: private test callback at actual enumeration boundary would commit the staged upload under old lock ordering; repaired path refuses before callback, retry excludes other same-namespace mutation while allowing existing read-only stat, then deletes final object. Actual filesystem, no sleeps as race proof.
- `cargo test --locked -p aip-execution --test objects`: existing local lifecycle/quota/recovery/owner-isolation assertions and malformed-stage/noncanonical-directory negative test; no unowned bytes deleted. Generated abandoned stages still removed.
- `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --target-dir target --test privacy_http local_busy_erase_target_records_failure_then_retries_after_upload_commit`: actual disposable PG receipts and local storage with no Worker/external provider, direct request/run/erase-retry product routines. Verify FAILED target, incomplete request, existing bytes not misreported, committed stage erased on retry, untouched other owner and exact attempts. Full HTTP privacy fixture/MinIO/Auto remain separate.

No production file or DB touched, no release.
