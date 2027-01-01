# SDK — close an async operation stream even when its executor is saturated (2027-01-01)

Scoped ordinary SDK lifecycle follow-up, SDK-02. No public signature, generated binding, wire, server, or release policy change.

## Actual baseline

Main `7a3011fc9e466db6f0774168d86f9f5b0c3bd714`, tree `ca6106efb67f8b5af4f29a150277f23fc2dee65b`. The installed previously verified wheel `cad064cad4fb08dea20d211d917bbab928ba1f691d79e526aaa1be3da7525d85` (all imported SDK module bytes identical to the freshly built exact owner reference, SHA256 `ea6eb0b20a0d2f8c6a4dce1b794b9de61924ca5a23e1a660c553f3bdcfaeb6e1`) had a deterministic lifecycle mismatch. A valid application configures its event loop's default executor with one worker. The asynchronous read occupies that worker waiting for an actual local HTTP body. The caller requests `aclose()`; the close is scheduled behind that pending read, so cannot wake it. On real 3.12.16 and 3.9.25 closing timed out while the read and socket remained open. Two permanent baseline subcases (decimal-string-v13/safe-number-v13) reproduce TimeoutError on each interpreter. Cleanup explicitly cancels the task to avoid leaving a connection behind. One request.

## Correction

Use the same existing synchronous socket shutdown/close path that already handles task cancellation, instead of queueing it on the occupied read executor. This requires no new executor/threads or new client interface. Socket shutdown wakes the blocked recv before closing its response. Retain the existing async iterator closed fence, serialization, cancellation and terminal semantics. Test actual close under a half-second bound, both pending reads ending, the server observing transport disconnect, executor worker usable again, repeated close, unavailable incomplete result, and exactly one admitted request; both existing ID wires. No generated or SDK public API source changed.

Exact implementation/test checkpoint `89cab5dc2c7399d5266c8157ea85739d89695f9c`, tree `e34ac69afe4bafaafeb83086c3ea6a24b10b7b3a`. Candidate wheel SHA256 `127ca81ac3c2b78cf5e2c5e904bace449a0a6e3f726b5a359d8238547e4c9d1e`. Built offline via copied SDK package prepare and pip wheel. Exact current owner/candidate archive member names unchanged; only `aip_sdk/_operation_stream.py` and dist-info RECORD differ. The actual previously installed baseline has identical runtime modules to exact current owner; its metadata differs because the intervening owner README was corrected.

## Actual proof

- Installed candidate complete operation stream suite **24/24 PASS** on Python3.12.16 (2.010s) and **24/24 PASS** on Python3.9.25 (5.267s). Zero skipped and zero failed. New single-worker test runs both wire subcases; the earlier queued read, active/waiting cancellation, close, error and terminal ownership regressions are retained.
- Pinned mypy2.4.0 actual strict package check, six files: PASS.
- No Rust/runtime build required; existing generated typing gate previously observed on main source with this private runtime's immediate predecessor remains 15 PASS /4 known pyright private-use FAIL, not re-run for this one-line implementation-only lifecycle change. No gate suppression or changed acceptance status. Full RC not performed and RELEASE_BLOCKED.

| Raw observation | SHA256 |
|---|---|
| single-executor-baseline-312/39.log (identical) | 9151f5e108e941013051e795441c39a8b1cb2dc8c0efacef9da5e774c46e82ac |
| permanent-baseline-312.log | 2d37ec5e680f6585803a41d2fca09f5fbfbd776e9be27c0a02b4b68dc78d47c7 |
| permanent-baseline-39.log | abb62db4ec4704a5650546b461a9de38b68a58009851de3a731ca4d2cdbdf31f |
| final-full-312.log | 37bdaf528032fed515425d6fba3f02b23c1bb859e8a87cf95048bb6a9cd2fa3c |
| final-full-39.log | 14d10a81c5740e189c73836f2b7ac47e3a582f655cbb4a186bc100e36a3d6b80 |
| strict-source.log | ab35ee42183d4d6d3ba483825ab037d18a5a15622d03be01d82220b1564851ff |
| wheel-member-diff.log | a5c696c8b9ad71de331d5be3b64101c717b9f95261c7c5059c861c5658cabe9e |

Private raw logs and both exact current reference/candidate wheels retained; no new acceptance rows or completion claims.
