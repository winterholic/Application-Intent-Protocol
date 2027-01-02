# Managed admission isolation candidate (2027-01-02)

Status: source candidate only; native execution and regression NOT_RUN. Current approved managed owner quotas, rate windows, and receipt semantics are unchanged.

PostgreSQL owner-lock admissions assume the count/current-state query after acquiring a lock can see the preceding holder's commit. The pool does not override a deployment's session default isolation; on REPEATABLE READ a snapshot opened before or by the advisory lock may remain stale. Distinct keys can then create separate rows beyond a bounded owner quota. A competing new rate-window scope can similarly fail to observe the winner's first inserted row.

This candidate selects READ COMMITTED only in the existing lock-based managed HTTP file/queue/message admission transactions, trigger-to-job acceptance (including its existing atomic marker), object-ledger transactions which serialize by owner/seed or row lock, and rate-window admission. The explicit native/worker effects isolation, SQL snapshot/read paths, provider callback scope, permissions, replay checks, quota values and public configuration are otherwise unchanged.

Actual validation required:
- `cargo test --locked -p aip-execution --test lock_admission_isolation`
- `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --offline --test managed_admission_rr`
- Group retained object ledger, rate limit, managed multipart and durable/trigger tests on existing owned DB/environment. Real worker Auto and external provider tests remain their existing separate gates; never substitute an unsandboxed product claim.
- Run the new test files/wrapper registration against unchanged runtime baseline first to obtain causal actual evidence; then exact candidate with same inputs. Observe both blocked contenders through PostgreSQL activity before releasing lock, log actual results and owner totals. Cleanup only disposable owned schemas. Trusted synthetic HTTP fixture delays every job an hour; no worker callback/provider invocation. This test mode does not claim product Auto support.

The new HTTP race directly exercises file, job and message client admissions, not trigger RR admission; retained trigger tests are required for the unchanged atomic marker behavior. No acceptance or RC advancement is asserted before actual validation. No MySQL parity is projected.
