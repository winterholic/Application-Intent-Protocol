# Founder decisions: AUTH-05, BIZ-02, FLOW-02, JOB-02 (2027-01-02)

Status: decisions recorded; nothing here is product acceptance. Source design audit (read-only, main `bcdf1c96`) is reproduced below the decisions. Checklist states are unchanged.

## Decisions (asked to the founder on 2027-01-02, answers verbatim option labels)

| ID | Question | Decision |
| --- | --- | --- |
| D-1 | Multiple external IdPs | **A**: keep `auth` as is and add `auth.issuers[]`; built-in accounts may use a separate `accounts.issuer`; principals managed per issuer; unchanged configs behave exactly as today. |
| D-2 | Per-route/operation allowed credential kinds | **A**: service config `auth.route_policies`, narrowing only, no definition/digest change; where a policy exists anonymous callers are refused by default (`anonymous: true` opts in); routes without a policy unchanged. |
| D-3 | Linking one person across IdPs | **A**: explicit operator link only (`principal bind` per issuer), no automatic linking; documented as unsuitable for deployments needing erasure until the multi-issuer erasure boundary is closed. |
| D-4 | Partial failure in bulk (DD-07) | **A**: keep all-or-nothing; opt-in `report: "all"` lists every failed target at once (unauthorized targets still indistinguishable); workflow `collect` gains `step.failures`; defaults unchanged. No `partial` mode. |
| D-5 | Saga / compensation (OI-X1) | **A**: per-step `compensate <op> with {…}`; on failure or cancel, compensate succeeded steps in reverse, one at a time, as ordinary jobs; stop at an UNKNOWN step until an operator settles it. |
| D-6 | Compensation records (follows D-5 A) | Not asked separately; proceed with the audit's recommended **A** (new compensation table only in deployments that declare compensation, existing step-state constraint untouched, status gains `compensation`, operator command to resume after settlement, user cancel also compensates). Any deviation returns to the founder. |
| D-7 | Configurable backoff | **A**: `job_policies` `backoff {initial_ms, max_ms, multiplier, jitter}`, jitter off by default; omitted = current 1s→30s doubling. |
| D-8 | Server-side resolution of UNKNOWN effects | **A**: keep current behaviour (no server self-lookup, no resend); add operator bulk lookup (`effects list --lookup`), settlement stays explicit. |
| D-8b | Declarative HTTP status retry | **A**: per-integration opt-in `retry {statuses, honor_retry_after}`, only when the provider responded; lost responses stay UNKNOWN; same idempotency key. |
| D-9 | Dead-lettering outbox/trigger rows | Not asked; proceed with the audit's recommended **B** (no behaviour change; make stalled topics visible via metrics/CLI). |


## Standing founder instruction (2027-01-02)

The founder instructed: stop asking mid-work; pick the recommended option whenever it fits the AIP principles (docs/PRINCIPLES.md), and record it. Applied now to the three questions left open from DEFAULT-BIZ:

| Open item | Chosen (recommended, principle-fit) |
| --- | --- |
| Expose `appCode` to worker extension code | Not now: keeps every existing job digest identical (compatibility rule); revisit only with an opt-in that adds facts only when used. |
| WP-3: caller override of a defaulted field | Keep current: allowed only when the field is listed in `expose create fields`; otherwise the server default applies. |
| WP-3: defaults in the public contract fingerprint | Keep current: defaults do not change the public contract fingerprint (server-side behaviour; execution digest still covers them). |

Compatibility rule applies to every package: new facts/config keys appear only when used; existing definitions keep identical digests and outputs.

## Design audit (verbatim)

# AIP design audit: AUTH-05, BIZ-02, FLOW-02, JOB-02 (read-only, 2027-01-02)

Method: read `docs/PRINCIPLES.md` (there is no repo-root PRINCIPLES.md; the canonical file is `docs/PRINCIPLES.md`), the checklist rows AUTH-05 / BIZ-02 /
FLOW-02 / JOB-02 / INT-02 (`04-IMPLEMENTATION-CHECKLIST.md:107,141,152,163,205`), `ACTIVE-PACKAGES.md`, `docs/DECISIONS.md` (Open list), the
`plan-docs/decisions/*` records that touch these areas, `product/{ACCOUNTS,IDP-RUNBOOK,MANAGED-EXECUTION,CONFIG-INTERPRETATION}.md`, and then the code on main
(HEAD `bcdf1c96` at read time). Nothing was built or run; no file in the repo was edited. Every `.aip`/JSON example below is **not compiler-checked**.
Line numbers drift (Dot pushes every few minutes), so function names are given next to them. `확인 필요` marks a claim I did not verify.

Format follows `DEFAULT-BIZ-design-and-founder-decisions-2027-01-02.md`: sec. 0 architecture facts, sec. 1-4 per area (exists / acceptance / gap / design / packages),
sec. 5 founder questions, sec. 6 ranking, sec. 7 coordination, sec. 8 unverified list.

## 0. Facts that shape all four areas

- Product path only: `engine/aip-definition`, `engine/*`, `crates/aip-{service,migrate,auth,execution}`, SDKs in `product/sdk`, `product/python`. `crates/aip-syntax` and
  `crates/aip-sema` (PoC `.aipoc`) are not touched by any design below. `spec/grammar.md` still documents `each … partial` (PoC grammar, `spec/grammar.md:362,375`); it is
  **not** a product feature and must not be quoted as one.
- **Compatibility rule (already decided, DEFAULT-BIZ Q1-Q4):** a new facts key appears only when new syntax is used. Here it splits in two: definition syntax follows the rule
  literally (digest and canonical fingerprint of existing definitions unchanged; compat gate `spikes/spike-v5-sdk/tests/{canonical_golden,language_compat_golden,legacy_fingerprint_golden}`),
  service-config additions follow the DEFAULT-01 law (omitted = today's behavior, frozen reference `effective_config/service-defaults-v1.json` unchanged for old keys, every new key gets a row in
  `crates/aip-service/src/effective_config/interpretation.rs`, which has a registry-parity test). Several items below deliberately live in **service config, not the definition**, exactly
  to keep digests identical and because the repo already decided that retry counts are operations, not business meaning (`product/MANAGED-EXECUTION.md` "시도 횟수를 정의 문법이 아니라 서비스 설정에 둔 이유").
- **Host limits that decide what "real native proof" can mean today** (`ACTIVE-PACKAGES.md`, `PRODUCT-capability-batch-2027-01-02.md:30`): the isolated Worker does not start on this host
  (bubblewrap `NETLINK_ROUTE` denied), live MySQL is NOT_RUN (no server/container), supported browser NOT_RUN. So every row below that touches jobs/workflows states its proof at the level that
  is actually reachable: real PostgreSQL + real `aip service` process or real store, **no Worker**. Worker-executed paths are explicitly `NOT_RUN`, never substituted. PG17 is at
  `/opt/homebrew/opt/postgresql@17/bin`; existing store-level patterns: `crates/aip-execution/tests/{jobs,workflow_store,job_redrive_eligibility}.rs` (DSN through `aip_test_support::test_database_url!()`),
  `crates/aip-service/tests/job_effects_cli.rs` (real CLI + local provider stub), HTTP-level pattern `crates/aip-cli/tests/pg_accounts_http.rs`.
- Two adapters: PG and MySQL. Jobs/workflows have a parallel MySQL implementation (`crates/aip-migrate/src/mysql_jobs.rs`, `crates/aip-service/src/mysql_jobs/workflows.rs`, `mysql_service.rs`). Built-in accounts are **PG only** (`ACCOUNTS.md`). Every package below says what MySQL gets (compiled/explicit refusal/live NOT_RUN).

## 1. AUTH-05 external IdP + composite auth

### 1.1 What exists (file:line)

Verifier
- One issuer, one audience, one key source: `crates/aip-auth/src/lib.rs:32-39` `Config{issuer,audience,jwks,provisioning}`; `JwksSource::{File,Https}` `:104-108`; `validate_shape` `:496-543`
  (https-only issuer, no credentials/query/fragment in URL). Service config field `pub auth: aip_auth::Config` `crates/aip-service/src/lib.rs:997`.
- `verify_token` `:723-778`: RS256 only, `typ: at+jwt`, forbidden header params, `kid` required, key from cache/JWKS (`key_for` `:641`), `validation.set_issuer(&[&self.config.issuer])` `:752`, audience `:753`, `exp-iat ≤ 900s` `valid_access_window` (`issuer.rs:22`).
  The cause taxonomy (`auth.issuer_mismatch`, `auth.unknown_kid`, …) is in `engine/aip-transport/src/auth.rs:21-45` `explain_cause`.
- Principal mapping: `session_for_verified_claims` `:792-808` looks up `aip_principals WHERE issuer=$1 AND subject=$2` (`enabled`, `min_iat`, optional actor-resource SQL); unbound → `auth.principal_unbound`, never anonymous.
  Auto-provisioning `provision_or_session_for` `:810-990` (off by default; reads `username_claim`/`email_claim`, `require_email_verified`, `fixed_defaults.primary_group_name|activated`, single `actor_resource`).
  Operator binding: `aip service principal bind|revoke` (`crates/aip-service/src/lib.rs:918-931,3998-`); **`bind` has no `--issuer`; it uses `config.auth.issuer` (`:4001`)**.
- The storage model is already issuer-scoped: `aip_principals(issuer,subject,…)` (PG `aip-auth/src/lib.rs:800`; MySQL PK `(issuer,subject)` `aip-migrate/src/mysql_driver.rs:557`), `DurablePrincipal{issuer,subject,actor_id,issued_at,min_iat}` (`engine/aip-transport/src/auth.rs`
  via `aip_execution::principal`), job grants and owner hashes carry the issuer, API keys store `(issuer,subject)` (`aip-migrate/src/pg_auth.rs:89-91`). So **the data model needs no migration for more than one issuer; only the verifier, config and CLI are single-issuer.**

Built-in accounts, sessions, API keys (CL-AUTH, integrated)
- `crates/aip-service/src/pg_accounts.rs`: `AccountsAuthenticator` `:1399-1441` wraps the *unchanged* `AuthenticatorImpl`; `verified()` `:1253-1285` routes by credential shape: cookie-session secret `aips_<64hex>` → `verify_cookie_session` `:1299`, `aipk_<id>_<secret>` → `verify_api_key` `:1320` (SHA-256 digest, constant-time compare, `row.issuer != self.issuer_name` check), otherwise a JWT through `verifier.verify_token`; "own token" decided by the verified header `kid == accounts.kid` (`is_own_kid` `:1293`) — a token with the service's own `kid` must carry a live `sid`, any other `kid` is an external token on the unchanged path.
  `provision_or_verify_session` `:1410-1418` never auto-provisions for own/API-key/cookie credentials.
- Built-in account tokens are minted by `LocalIssuer` (`aip-auth/src/issuer.rs:37-`) **with `iss = auth.issuer` and `aud = auth.audience`** and the service's public key must be inside `auth.jwks` (`ACCOUNTS.md` "토큰은 `auth.issuer`와 `auth.audience`를 그대로 쓰고 …"; startup round-trip check `pg_accounts.rs:474`). Accounts principals are `(issuer = auth.issuer, subject = account uuid)` (`accounts_cli.rs:147,191`).
- Authority never widens by credential kind: API key "권한은 그 principal의 actor 그대로이고 더 넓어지지 않는다" (`ACCOUNTS.md`), principal revoke/`min_iat` floor stops keys, tokens and cookie sessions alike. Durable grants re-check `enabled`+`min_iat` only (`verify_durable`), documented limit for key/session revocation.
- ACCOUNTS.md already states that accounts and an external IdP may run together ("같은 서비스에서 둘을 함께 쓸 수도 있다") — but only as **one** IdP whose issuer string *is* `auth.issuer`.

Route level
- Authentication is uniform per request: bearer → `Authenticator::verify_session` (`engine/aip-transport/src/auth.rs:53-100`), no token = anonymous, bad token = rejected (no downgrade). What a caller may do is decided only by the definition's `allow`/`rows read`/`expose` (`docs/PRINCIPLES.md` "요청의 자유와 실행 권한을 분리한다"). There is **no** per-route or per-operation statement of "which credential kind / which issuer may call this" in either the definition or service config (I found none; `확인 필요` for a less obvious place: `grep` over `crates/aip-service/src/lib.rs` `Config` fields shows only `rate_policies`, `allowed_origins`, metrics token, webhooks).
- Other auth-related surfaces that are *separate* mechanisms: metrics token (`engine/aip-transport/src/lib.rs:2215-2223`), webhook signing secrets, service principals for triggers/message handlers bound to the single configured issuer (`crates/aip-service/src/triggers.rs:80-86,205-209`; `MANAGED-EXECUTION.md:532`), user OAuth links for *outbound* provider calls (`user_oauth*`, HTTP-06; not login).
- MySQL has its own `credentials` password provider (`mysql_auth.rs`) built on the same `aip_auth::Config`; it is independent of `accounts`.

Evidence on file: real Keycloak 26.2.5 container smoke (`scripts/smoke-keycloak.sh`, `conformance/keycloak/smoke-check.mjs`, 12 checks, in `product/IDP-RUNBOOK.md` table), local mock HTTPS JWKS tests (`crates/aip-auth/src/idp_tests.rs`, `tests/jwt.rs`), accounts HTTP tests (`crates/aip-cli/tests/pg_accounts_http.rs`, includes "`sid` claim 있는 외부 토큰과 `kid`로 정하는 내장 세션" and "외부 IdP 토큰 경로 불변").
RC-01 rows for AUTH-05 (`RC-01-exact-current-…55b86879…md:45`): "Earlier route only" (PostgreSQL OAuth no-job native + provider-policy receipt); remaining "Actual controlled IdP and all route principal semantics".

### 1.2 Acceptance (checklist row) vs gap

Acceptance: "명시적 선택/경로 정책·principal mapping; 앱별 인증 서버 불필요" / proof: "통제된 실제 IdP 및 경로별 인가 동등성". Capability standard (`03-CAPABILITY-STANDARD.md:9-20`): 외부 IdP 허용, 인증 수단과 업무 principal/인가 분리, 세션·토큰·API key 각각 실제 수명·실패 경계.

| Acceptance term | Today | Gap |
|---|---|---|
| multiple issuers / IdPs | exactly one (`Config`) | cannot accept e.g. an enterprise IdP **and** a customer-facing IdP; cannot run accounts + IdP as distinct issuers |
| coexistence with accounts + API keys | works only when IdP issuer string == `auth.issuer`; accounts tokens then claim the IdP's `iss` | **namespace confusion**: accounts principals and IdP principals share `(issuer, subject)` space. An IdP that lets a user influence `sub` could present `sub = <account uuid>` under the same `iss` and resolve to that account's principal (external path does the same lookup, `pg_accounts.rs:1267`). Exploitability depends on the IdP and on uuid secrecy: `확인 필요`. Account ids are random uuids (`pg_auth.rs:62`). Should be characterized by a test before any design ships. |
| explicit selection | `auth` present/absent, `accounts` present/absent | no way to say "this deployment trusts IdP A for staff and IdP B for customers" |
| route/operation-level policy | none | cannot restrict an operation to machine keys, or to one issuer, without app `allow` code that cannot even see the credential kind (Session has no credential kind; `Session{actor_id,actor_resource_id,durable,expires_at}`) |
| principal mapping | `bind` (one issuer), auto-provisioning with fixed claims | no `--issuer`; one actor resource; no claim→role/field mapping; no cross-issuer linking of one person |
| 경로별 인가 동등성 | asserted by design (all credentials resolve to an actor then the same `allow`) | **no test** that proves identical decisions for IdP-JWT / session / API key / cookie across read, write, durable job, stream, SSE/WS, result revalidation |
| controlled real IdP | Keycloak single realm smoke exists | two-issuer case never run; container runtime availability on this host `확인 필요` (`/opt/homebrew/bin/docker` exists, daemon not probed; `ACTIVE-PACKAGES.md` says MySQL container runtime unavailable, so BLOCKED_ENV is plausible) |

### 1.3 Recommended design

Principles: credential ≠ authority; a route policy may only **narrow** (the same "narrow-only" rule as budget presets); the definition stays portable across IdPs, so the new surfaces are service config; existing configs behave byte-identically.

**D-AUTH-a multi-issuer verifier (service config, additive).** Keep `auth{issuer,audience,jwks,provisioning}` exactly as is (issuer #0, name `default`). Add optional `auth.issuers: [{name, issuer, audience, jwks, provisioning?}]` (names `[a-z0-9_-]{1,32}`, unique; issuers unique; each validated by the existing `validate_shape`). `verify_token` peeks the **unverified** `iss` only to select which issuer state (key cache, audience, provisioning) to verify against; the chosen config then re-enforces `iss` exactly as today (`:752,:772`), so the peek never grants trust (unknown `iss` → `auth.issuer_mismatch`, same as today). New file `crates/aip-auth/src/multi.rs` holds the issuer table and selection; `AuthenticatorImpl` changes from one `Config` to an issuer list of length ≥1 (length 1 = current behavior, so existing tests are the regression). `VerifiedClaims.issuer` already flows to the principal lookup. Key cache/refresh/`MAX_STALE_KEYS` logic (`:21-25`) becomes per-issuer state; the single-flight refresh lock must be per issuer (`확인 필요` how `KeyState`/`refresh` at `:329-339` should be split; `KeyState` is one struct per authenticator today).
**Accounts issuer.** `accounts.issuer` (optional, default = `auth.issuer` = today). When set to a URL distinct from every external issuer, the provider mints with it, its `(issuer,subject)` namespace is disjoint from the IdPs, and the collision in 1.2 disappears. Setting it is the *recommended* configuration and the runbook says so; the legacy same-issuer mode keeps working (no forced migration) and gets a `preflight` warning when an external issuer equals `accounts` issuer. Its public key still has to be in the JWKS of that issuer entry (`jwks.file` for a local-only issuer; `validate_shape` currently requires https for `issuer`, local issuers already satisfy that with a URL string that is never fetched).
**CLI.** `principal bind|revoke --issuer <name>` (default = `default`), `api-key issue --issuer`, `accounts` commands unchanged (they use the accounts issuer). `aip service principal` output names the issuer.
**D-AUTH-b route policy (service config, narrow-only).**
```json
"auth": { "route_policies": [
  {"match": {"operation": "exportReport"},   "credentials": ["session", "idp:staff"]},
  {"match": {"apply": "Ledger.*"},           "credentials": ["api_key"]},
  {"match": {"path": "/stream"},             "credentials": ["session", "api_key", "idp:*"]}
]}
```
Semantics: evaluated after a session is verified and before `allow`; a request whose credential kind is not listed is `WIRE.UNAUTHENTICATED` with cause `auth.credential_not_allowed` (same opacity rule as every other cause: caller sees the generic code, log/`developer_diagnostics` sees the cause). No match = today's behavior. It can never grant: the actor and `allow` are unchanged; an anonymous caller stays anonymous and is judged by `allow` exactly as now (a policy that lists kinds does not forbid anonymous unless `anonymous: false`, decided by question D-2). Needs `Session` to carry `credential: {kind, issuer_name}` (new private field set by the verifier/accounts wrapper; `Session::new` callers keep default `Unknown` → treated as not matching any restrictive policy, fail closed). New file `engine/aip-transport/src/route_policy.rs` (pure matcher + parse) and **one** call site in the server dispatch (`engine/aip-transport/src/lib.rs`, hot file; `확인 필요` exact site; the three recheck paths `recheck_read_principal`/`recheck_principal`/`same_write_principal` `lib.rs:1697-1740` must compare `credential` too or the policy can be bypassed on result revalidation).
**D-AUTH-c principal mapping.** (1) `principal bind --issuer` above. (2) per-issuer `provisioning` reuse (already a struct). (3) account linking: several `(issuer,subject)` bound to the **same** actor is already legal in the data model (`aip_principals` has no uniqueness on `actor_id`); what is missing is the operator command and the privacy boundary: the erase/close path explicitly does **not** cover "복수 issuer/subject의 모든 저장소 namespace" (`product/OPERATIONS.md:394`, `PRODUCT-atomic-erase-export-admission…md:5`), so multi-alias actors must not be enabled for privacy-sensitive deployments until that boundary is accepted. Claim→role/field mapping and the tenant claim (`OI-TN2` T2-B "다음 결정 후보") are out of scope here and listed as decisions, not designed.
**MySQL:** `aip_auth::Config` is shared by `mysql_service.rs:373,457-459` (`credentials`). Multi-issuer is compiled into the shared verifier but the MySQL service keeps the single-issuer config path; `auth.issuers`/`route_policies` on a MySQL deployment are refused at config load (explicit, like `ACCOUNTS_UNSUPPORTED`), live MySQL NOT_RUN.

### 1.4 Work packages (AUTH-05)

| WP | Scope | Files (new first) | New public syntax/config | Risk | Tests (incl. real PG native proof) | Needs decision |
|---|---|---|---|---|---|---|
| A0 | **Characterization + equivalence matrix on what exists** (no product change): same principal, same `allow` outcome for IdP-JWT (local JWKS), built-in token, cookie session, API key across read, apply, durable job enqueue, stream/SSE result revalidation, revoke/`min_iat` floor; plus a *characterization* test recording today's behavior when an external token carries `sub = <account uuid>` under the shared issuer (documents the 1.2 risk; flipped by A3) | new `crates/aip-cli/tests/pg_auth_equivalence_http.rs` (pattern `pg_accounts_http.rs`), optionally `product/tests/auth-credential-equivalence-native.test.mjs` | no | low | real `aip service serve` + own PG17 cluster; expected pass count to report; everything on PG only | no |
| A1a | Internal refactor: `AuthenticatorImpl` holds an issuer list of exactly one; per-issuer key state split; no config change | `crates/aip-auth/src/multi.rs` (new), small hunks `lib.rs` | no | medium (shared verifier, hot `lib.rs`) | existing `aip-auth` unit+`tests/{jwt,durable}.rs` unchanged and green; `idp_tests.rs` unchanged | no |
| A1b | `auth.issuers[]`, issuer selection, audience per issuer, per-issuer provisioning, preflight/effective-config/interpretation rows, MySQL refusal | `multi.rs`, `crates/aip-service/src/effective_config/interpretation.rs` rows, `preflight.rs`, small `lib.rs` hunk (`Config`) | **yes** (service config) | medium-high | two local JWKS issuers (test CA pattern of `idp_tests.rs`): each verifies only its own `iss`/`aud`/`kid`; cross-issuer kid reuse, issuer with same `sub` → distinct principals; unknown `iss`; per-issuer outage must not block the other (stale-key/refresh isolation); real-PG HTTP proof `/read` under each issuer | D-1 |
| A2 | `principal bind|revoke --issuer`, `api-key issue --issuer`, accounts issuer decoupling (`accounts.issuer`), preflight warning for same-issuer mode, A0 characterization flipped for the distinct-issuer configuration | `crates/aip-service/src/accounts_config.rs` (+1 key), `accounts_cli.rs`, `pg_accounts.rs` hunks (CL-AUTH files) | **yes** | medium | `pg_accounts_http.rs` extended: accounts issuer ≠ IdP issuer, `sub = account uuid` from the IdP resolves to **no** principal; API key per issuer; revoke per issuer | D-1 |
| A3 | Route/operation credential policy (`route_policy.rs`), `Session.credential`, recheck parity | `engine/aip-transport/src/route_policy.rs` (new), `auth.rs` (Session field), one site in `lib.rs`, `aip-auth`/`pg_accounts` set the kind | **yes** | medium-high (touches Dot's hot transport files, security-critical) | real HTTP: same op allowed for session, refused for API key and vice versa, refusal opaque to caller, cause in log; anonymous unchanged; result revalidation after credential change; `allow` still decides; default (no policy) byte-identical responses | D-2 |
| A4 | Multi-alias actor linking operator command + erase-namespace coverage | `accounts_cli`/`lib.rs` Principal, privacy code | yes | high (privacy) | erase/close with two aliases | D-3 |
| A5 | Controlled real IdP: extend the Keycloak smoke to two realms (= two issuers) | `scripts/smoke-keycloak.sh`, `conformance/keycloak/*` | no | low | needs a working container runtime; **BLOCKED_ENV if `docker` daemon is not usable (`확인 필요`)**; otherwise the claim is only "two local mock issuers", which must not be called "real IdP" | no |

Not designed: social login, MFA, SAML, user deletion/email change (all listed as unsupported in `ACCOUNTS.md`), tenant claim, IdP-group→role mapping. AUTH-05 cannot reach DONE without A5 (the row says 통제된 실제 IdP).

## 2. BIZ-02 bounded iteration over lists/batches

### 2.1 What exists

Synchronous, all-or-nothing, bounded:
- `expose apply T { target id[, where]; bulk maxRows N }` — `bulk maxRows` is mandatory, 1..`MAX_BULK_ROWS`, "무제한 기본값 없음" (`sema.rs:2064-2065`; `spec/definition-syntax.md:203`). Runtime: `parse_ids` rejects `raw.len() > bulk` with `WIRE.BULK_LIMIT` (`engine/aip-write/src/lib.rs:472-479`), `TargetSpec::Where` over the bound also `WIRE.BULK_LIMIT` (`:775`), `judge` walks the locked rows and returns the **first** `FORBIDDEN`/`INVALID_STATE`/`RULE_REFUSED`/`MISSING_TARGET` (`:735-775`), i.e. a batch is one unit: first failure rolls back everything, later items are never reported. `NOT_SAME_SCOPE` after visibility/permission (`:778-783`).
- Effect fan-out: `update many R maxRows N [when]`, `delete many R maxRows N [when]` (1..1000, parent-reference condition; the bound is over **all parents' target rows together**; over it → `WIRE.EFFECT_TARGET_MISSING` and whole write cancelled; zero rows is success) (`sema.rs:2492,2552`, `aip-write/src/lib.rs:1177-1190`, `spec/definition-syntax.md:193-195`). Evidence: `BIZ-02-ordinary-conditional-bounded-many-effect-2027-01-01.md` (4 native cases; "general partial success … MySQL … unproven").
- Caller-composed: `bundle` (≤20 ops, ≤1000 touched rows, `BUNDLE_MAX_OPS/ROWS`, `composite.rs:12-20`, `SDK.md:259`) and `compose` (≤10 steps, creates/ids handles, bound per created target `aip-write/src/lib.rs:3436-3441`), atomic, later-step failure rolls back earlier ones (`SDK.md:270`).
- Reads are bounded by `budget{rows,…}` and pagination (not "iteration" in the BIZ sense).
Durable, bounded, with failure semantics:
- Workflow `each <list> as v max K` fans a step out into per-item child jobs: list = `List(Text|Int|Bool,1..64)` input or a prior step output; `K` = in-flight children 1..16 (`MAX_PARALLEL`, `workflow.rs:28,175`), ≤32 steps, ≤256 instances; `failure failFast|collect` (default failFast: first failure/cancel/unknown cancels the rest; collect: independent branches finish, dependents of a failed step are skipped, fan-out **keeps only successful items**, run FAILED if no result can be produced) (`spec/definition-syntax.md:149,159`; `workflow.rs:371-408` `classify`, `:513-` `plan`). `step.failed`/`step.succeeded` are **Ints** (counts). An item whose child is `UNKNOWN` (uncertain external effect) breaks the step (`workflow.rs:394-396,1201`), so uncertainty is never counted as success or failure.
- Idempotent child keys `wf:<run>:<step>:<idx>` (`workflow.rs:242 child_key`): a replayed sweep cannot enqueue an item twice.
Existing native tests: `product/tests/ordinary-bounded-many-effect-native.test.mjs`, `ordinary-direct-loan-bulk-native.test.mjs`, `ordinary-direct-loan-concurrent-native.test.mjs`, `ordinary-bounded-compose-*-native.test.mjs`, `DATA-06-ordinary-composite-contention-2026-12-30.md`, `BIZ-04-ordinary-handoff-and-cross-profile-capacity-2026-12-31.md`, `crates/aip-execution/tests/workflow_store.rs`. Exact assertion coverage of each `확인 필요` (I read names and evidence summaries, not every assertion).

### 2.2 Acceptance vs gap

Acceptance: "목록·일괄 처리에 실행 상한 및 실패 의미" / "경계/부분 실패/동시성 검증" (03-CAPABILITY-STANDARD: "bounded list 처리, 비용·실패·동시성 명시"). RC-01 says what remains: "General bounded iteration/partial failure contract and independent applicable adapters".

1. **Failure semantics are implicit, not a declared contract.** Sync batch = atomic + first-failure; durable batch = failFast/collect. Nowhere is this stated as one model a caller/AI can rely on, and the caller of a 30-item bulk learns only the first bad item (the exact DD-07 complaint: "1건 빼고 재시도 → 또 다른 1건 실패", `plan-docs/decisions/DD-07-bulk-success-unit.md` §B.1, **status 검증 필요, not decided**).
2. **No per-item outcome report** in either mode: sync error names one target in `msg` (not contract); workflow collect returns counts only (`step.failed` Int), so a caller cannot tell *which* items failed without reading child jobs.
3. **No general "for each item of a request list" in a synchronous write.** Transition `input` is scalar-only (Int/Decimal, ≤8, `definition-syntax.md:181`); list inputs exist only for `operation` extensions/jobs (`:115`). Bounded set operations (`update many … where`) and `compose` cover linked-row and id-list cases. Evidence of demand for anything more: in the largest real port (`porting/flaskbb/app.aip`) 34 of 40 `expose apply … bulk` are `maxRows 1` and `facereview.aip` 15 of 16 (DEFAULT-BIZ audit counts), i.e. real batch demand is small — **I found no repo evidence that an ordinary app needs in-transaction loops or partial success** (`확인 필요` outside those two ports).
4. **Proof gaps** (not semantics): boundary N/N+1 matrix across all bounded primitives incl. UUID wire; concurrent overlapping bulks; workflow `each` limits (64-item list, `max 16`, 256 instances, empty list) on a real store; collect-mode result shape; MySQL live (NOT_RUN). Partly covered (names above), not as one matrix with failure injection.

### 2.3 Recommended design

Keep the success unit as decided by the model: **a synchronous batch is atomic; a durable fan-out has the declared `failFast|collect` policy.** Do not add an in-transaction loop construct (`각 항목에 대해 …`): set-based bounded effects plus `compose` already express it, a loop would need its own cost/deadline accounting, and the repo has no demand evidence. Close the *information* gap instead:
- **B-report (additive, opt-in on the wire):** when a bulk `apply` (ids) is refused, the refusal may carry a bounded list of per-target failures — `failures: [{target: "11", code: "WIRE.INVALID_STATE"}]`, at most `bulk maxRows` entries, **computed only for callers who already passed `allow` on that target** (same rule as `require`: a target the caller may not see stays indistinguishable from missing, `aip-write/src/lib.rs:757-772`). Caller opts in with a request flag (`report: "all"`), default unchanged (first failure). Judging all rows already happens in one locked statement; reporting all instead of returning at the first is a change in `judge`'s loop (`:735-775`) plus one branch in error shaping. No idempotency record is kept for refusals today, so there is no replay-shape change.
- **Workflow collect result (additive):** `step.failures` as `List(Text)` of child error codes in item order (same typing as today's lists, max 64), available only when the step has `each`; present in facts only when referenced. Today's `failed/succeeded` unchanged.
- **Not recommended unless the founder asks:** `partial` bulk (per-target savepoint, per-item `{id, ok}` results). It changes the atomic unit the product promises (DD-02 W-I4/I7, D-A26 "원자적으로 실행"), needs a stored per-item result in the idempotency journal, audit per item, and a MySQL twin; the PoC's `each … partial` (`DD-07` §B.2) is PoC only. See question D-4.

### 2.4 Work packages (BIZ-02)

| WP | Scope | Files | New public syntax/config | Risk | Tests | Needs decision |
|---|---|---|---|---|---|---|
| B0 | Bounded-iteration **verification matrix** on existing primitives: bulk ids/where N and N+1, `update/delete many` boundary + multi-parent sum, bundle/compose caps, duplicate ids, concurrent overlapping bulks (same rows, opposite order), failure injection at item k → full rollback with no journal/audit/outbox residue, idempotent replay; numeric and UUID wire; workflow `each` on a real store: empty list, 64-item list, `max` 1 and 16, failFast cancels running children, collect continues, UNKNOWN child breaks the step, replayed sweep enqueues nothing twice (children simulated through the job store — **no Worker**) | new `product/tests/ordinary-bounded-iteration-matrix-native.test.mjs`, new `crates/aip-execution/tests/workflow_each_store.rs` (pattern `workflow_store.rs`); reuse existing fixtures | no | low | real PG17 for both; report exact counts; MySQL compile-only / live NOT_RUN | no |
| B1 | Declared contract text: one page "batch semantics" (sync atomic first-failure, sync opt-in all-failures, durable failFast/collect, UNKNOWN never counted) in `product/COOKBOOK.md`/`spec/definition-syntax.md` with the limits table; registry of the limits (`MAX_BULK_ROWS`, bundle 20/1000, compose 10, each 64/16/256) so docs can't drift | docs + a small test that scrapes constants (pattern of the registry parity test) | no | low | doc-consistency test | no |
| B2 | `report: "all"` for bulk apply + typed `failures` in the refusal; SDK read helper (TS/Python) | `engine/aip-write/src/report.rs` (new) + 1 hunk in `judge`/`apply` error path of `aip-write/src/lib.rs` (hot), `engine/aip-transport/src/lib.rs` shaping arm (hot), `wire_codes.rs`/`spec/wire-errors.md`, SDK sidecar file (new, pattern `refusal_sidecar.rs`) | **yes (wire: optional request flag + optional error field)** | medium (hot files, must keep non-`allow` targets opaque) | native PG: 30-target bulk with 3 bad → one call lists exactly the 3, a target the caller cannot see is *not* listed as distinct, default behavior unchanged byte-for-byte, rollback intact, both ID wires; MySQL twin (`mysql_write.rs`) compiled, live NOT_RUN | D-4 |
| B3 | Workflow `step.failures` | `crates/aip-execution/src/workflow.rs` (`Source`, `plan`), `engine/aip-definition/src/branch_step.rs`-style new file for typing, `hmap.rs` nothing (source strings) | **yes (additive source name)** | low-medium | planner unit tests + store test; facts only when used | D-4 |
| B4 | `partial` bulk | `aip-write`, journal, audit, MySQL | yes | high | — | D-4 option only; **do not start** |

## 3. FLOW-02 compensation / saga with uncertain external effects

### 3.1 What exists

- Workflow graph with step states `PENDING,DISPATCHED,WAITING,SUCCEEDED,FAILED,CANCELLED,SKIPPED,UNKNOWN` enforced by a **DDL CHECK** (`crates/aip-execution/src/workflow.rs:36,42-65`). `plan`/`classify`/`stop_plan` (`:513`, `:371`, `:430`) are pure functions: a failed/cancelled/skipped/unknown step makes dependents never start; failFast cancels running children and finishes FAILED once no child is running (`:430-460`); `failure_code` puts `WIRE.EFFECT_UNKNOWN` ahead of every other code (`:410-414`); `settle_child` maps a FAILED/CANCELLED child with an unsettled effect to `UNKNOWN` (`:1201`); wait/signal, expiry (`deadline_exceeded`), revoke, cancel all finish through the same `Finish` (`:318-323`). Hosts: PG `engine/aip-transport/src/durable/workflows.rs` (`sweep` `:23`, `advance` `:82`), MySQL `crates/aip-service/src/mysql_jobs/workflows.rs`. Restart-safe: all state in DB, `FOR UPDATE SKIP LOCKED` (`MANAGED-EXECUTION.md:709`).
- **No compensation in workflows.** `grep` for compensat/saga over `workflow.rs`, `durable/workflows.rs`, definition crate: none. `product/MANAGED-EXECUTION.md:705` describes failFast/collect only.
- Uncertainty guarantees (must be preserved): effect journal per run; a mutating HTTP effect whose outcome is not observed stays `UNKNOWN`/crash-stranded `PENDING` and is never resent by the runtime (`MANAGED-EXECUTION.md:832`; `effect_settlement.rs:1-8`); `jobs retry` refuses while any effect is unresolved (`crates/aip-service/src/lib.rs:3719-3735` → `WIRE.EFFECT_UNKNOWN`); cancel during an uncertain effect → `FAILED` + `WIRE.CANCELLATION_UNCONFIRMED` (`MANAGED-EXECUTION.md:145`; workflow `stop_plan` `:444-447`); operator settlement is the single audited way out (JOB-07: `aip service jobs effects list|history|settle [--lookup]`, append-only ledger `aip_effect_settlements`, `effect_settlement.rs:67-83`), decided 2026-12-26 with "Automatic resend … Rejected" (`plan-docs/decisions/JOB-07-effect-settlement-2026-12-26-claude.md`).
- The only compensation code in the product is a **legacy Mongo/Redis write-extension saga** inside one synchronous/durable extension call: `compensate: true` per step, reverse-order undo, `WIRE.COMPENSATION_FAILED`, saga log document, `unknown` status for a lost commit answer (`engine/aip-worker/src/external.rs`, `MANAGED-EXECUTION.md:316`, `spec/wire-errors.md:141`). It is port-specific (Mongo/Redis) and lives inside extension code, not in the definition.
- Design history: `docs/design/05-execution-model.md:88-100` (PoC-era) describes declared saga, `COMPENSATING→COMPENSATED`, a recovery loop that resolves unknown steps by lookup, and "irreversible effects only as the last step, enforced by the compiler". Whether this binds the product is **undecided**: `docs/DECISIONS.md:129` `OI-X1 분산 작업 보장 범위(on failure 보상 실행, saga)` is still **Open**. `확인 필요` that no later decision in `plan-docs/alignment` closed it (I grepped decisions/, not every alignment file).

### 3.2 Acceptance vs gap

Acceptance: "재사용 가능한 실패·보상 계약; 외부 효과의 불확실성 보존" / "중단·중복·부분 완료·대사" (03: "상태 전이·실패 처리·보상 동작과 중복 방지"; case: 주문→재고 예약→결제 성공이면 확정, 실패면 재고 복구). RC-01: "Controlled real effect provider compensation and reconciliation" remaining.
Gap: an app that needs "reserve stock, charge card, on later failure release stock and refund" writes the undo itself (extension code, or a second workflow the caller must remember to start), and nothing records which forward steps were undone. The failure path has a name (`WIRE.EFFECT_UNKNOWN`) but no contract for the steps that **did** succeed before the failure.

### 3.3 Recommended design (staged; gated by OI-X1)

Only the smallest slice that adds value without touching the UNKNOWN guarantees:
```aip
operation job placeOrder { input { orderId: Order.Id } allow actor != null
  workflow { failure failFast
    step reserve { operation reserveStock; compensate releaseStock with { orderId: input.orderId } }
    step charge  { after reserve; operation chargeCard;  compensate refundCard with { orderId: input.orderId } }  // illustrative, not a decision
    step confirm { after charge;  operation confirmOrder }
    result { … } } }
```
Semantics to propose:
1. `compensate <operation> [with {…}]` attaches a compensating **job operation** to a job step (not to `wait`; not to `each` in the first slice). Bindings may read `input`, the step's own output and earlier ancestors' outputs (same `Source` rule). The compensating operation is an ordinary job: its own `allow`, deadline, `job_policies` retries, effect journal and idempotency key `wf:<run>:<step>:c` — so a restart, replayed sweep or retry cannot compensate twice (this is the "중복 방지" the row asks for; reuse of `child_key` `workflow.rs:242`).
2. Trigger: the workflow is going to finish `FAILED` (`Mode::Run` failure, failFast or a collect workflow that cannot produce a result) or is cancelled by its owner (cancel → compensate is a question, D-6). After **no forward child is running** (the same condition `stop_plan` waits for, `:443`), the host dispatches compensations for steps that are `SUCCEEDED` and declared one, in **reverse completion order**, one at a time by default (dependency reversal; parallelism is later). Steps `SKIPPED` by `when`, `FAILED`, `CANCELLED` are not compensated (their effects were not applied, or were journaled as not applied).
3. **Uncertainty is never compensated automatically.** Compensation walks completed steps in reverse order. If the walk reaches a step that is `UNKNOWN` (or a `SUCCEEDED` step that has an unresolved effect), it **halts there**: nothing is guessed, resent or undone past that point. The workflow finishes `FAILED` with `WIRE.EFFECT_UNKNOWN` (today's code) and the status block lists which compensations ran and which are still pending. The operator settles the effect through the existing JOB-07 path, then compensation is resumed by a new explicit command (D-6). This keeps "기존 UNKNOWN 보장 유지": the runtime never guesses, never resends, never compensates an effect it cannot prove applied.
4. Reporting: the workflow status gets an additive `compensation` block: `[{step, state: PENDING|SUCCEEDED|FAILED|UNKNOWN|SKIPPED, job, error}]`, workflow result code unchanged (`WIRE.JOB_FAILED`/`WIRE.EFFECT_UNKNOWN`) so existing clients and `failure_code` behave identically. A failed compensation is terminal `FAILED` with `WIRE.COMPENSATION_FAILED` (existing registry code; its text today is Mongo/Redis-specific, so a new registry entry or a reworded shared one is needed: D-6).
5. Storage: **do not** widen the `aip_workflow_steps` CHECK. Use one additive table `aip_workflow_compensations(run_id, step, state, job_id, error, updated_at, PK(run_id,step))` created by `workflow::ddl` only for deployments whose definition declares `compensate` (ddl is installed at provision/first use; a missing table for a definition with `compensate` fails closed at startup like other infra checks `확인 필요` exact hook). No-compensation deployments create nothing and behave identically.
6. Facts: `steps[].compensate` present only when declared; `Spec::from_facts` returns `None` for an unknown shape so an old server refuses to run a newer definition instead of ignoring compensation (`workflow.rs:129-130` pattern, fail closed). Public canonical fingerprint changes only for definitions that use it.
7. Worker caveat: compensating jobs are ordinary jobs, hence Worker-executed. End-to-end proof on this host is `NOT_RUN`. `NATIVE-REST/WORKFLOW / Dot` is designing "worker-free durable native workflow scheduled effects" (BLOCKED_DECISION). **A native `apply` step kind would be the natural compensation executor; do not build a parallel mechanism** — build the planner/store/status part now against job steps and leave the step kind open.

### 3.4 Work packages (FLOW-02)

| WP | Scope | Files | New public syntax/config | Risk | Tests | Needs decision |
|---|---|---|---|---|---|---|
| F0 | **Characterize/verify the existing failure contract on a real store:** failFast with a running sibling (cancel requested, not finished until confirmed), dependents skipped, collect semantics, `UNKNOWN` child blocks dependents and wins `failure_code`, settle `applied`/`not-applied` then explicit `jobs retry` continues the **same** run without duplicate effects (workflow child variant of `job_effects_cli.rs`), cancel during `UNKNOWN` → `CANCELLATION_UNCONFIRMED`, expiry and revoke mid-flow; restart between passes | new `crates/aip-execution/tests/workflow_failure_store.rs`, extend `crates/aip-service/tests/job_effects_cli.rs` pattern; children simulated via `Store`/`settle_child`, provider stub is the existing local HTTP stub | no | low | real PG17; counts reported; Worker/MySQL `NOT_RUN` | no |
| F1 | Definition: `compensate <op> [with …]` on job steps in all five forms (A/E text, H `"compensate": {"operation": …, "with": …}`), sema checks (operation exists and is a job, inputs fully bound, no `each`/`wait`, reads only `input`/ancestors, **compensating operation must not itself declare a workflow compensation**, irreversible-last rule if D-6 asks), facts key only when used | new `engine/aip-definition/src/compensate.rs`; small hunks `parser.rs`, `hmap.rs` (step key allow-list ~`:671`), `sema.rs` `workflow_facts` (`:3756`, hot), `codes.rs`, `syntax_card.rs` | **yes (syntax)** | medium | five-form parity test (`crates/aip-cli/tests/compensate_forms.rs`, pattern `ordinary_predicate_reuse.rs:54`); sema refusals; golden corpora unchanged | D-5, D-6 |
| F2 | Planner + store: `compensation_plan` pure function next to `plan` (reverse order, one at a time, halt at `UNKNOWN`), `aip_workflow_compensations` table, status block, idempotent keys | new `crates/aip-execution/src/workflow_compensate.rs`, new ddl in the same file; 1 hunk in `workflow.rs` `Spec`/`StepSpec` (+`compensate`) | yes (status field) | medium-high | pure unit tests for every ordering/halting case; real PG store tests: crash between compensation dispatches, replayed sweep, two sweepers, compensating job fails (`COMPENSATION_FAILED`), compensating job `UNKNOWN` | D-6 |
| F3 | Hosts: PG (`durable/workflows.rs` `advance`) and MySQL twin | `engine/aip-transport/src/durable/workflows.rs` (hot dir), `crates/aip-service/src/mysql_jobs/workflows.rs` | no | high (two hosts, hot) | PG real service up to Worker boundary; compile MySQL, live NOT_RUN | D-6 |
| F4 | Operator + SDK surface: compensation state in `jobs`/workflow status, resume after settle (`jobs … compensate --id` or automatic after settle, per D-6), TS/Python typed status | `crates/aip-service/src/lib.rs` Jobs enum (hot), SDK files | yes | medium | CLI test after settle; SDK type tests | D-6 |
| F5 | Controlled real provider compensation + reconciliation (the row's real proof) | provider stub is local HTTP; real provider not available | no | — | **BLOCKED_ENV**: needs Worker + a controlled provider; do not substitute a mock and call it real | no |

## 4. JOB-02 retry / backoff / attempts / error classification / DLQ / reconciliation

### 4.1 What exists

- **Attempts:** service config `job_policies:[{operation|operations, max_attempts 1..10 (default 3), retry_uncaught_errors}]`, partial override inheriting defaults, duplicates/unknown keys refused at start (`crates/aip-service/src/triggers.rs:100-132`, `MANAGED-EXECUTION.md` "재시도 정책"); recorded on the run at accept time so an operator change never alters an accepted run (`jobs.rs:89-95`); run budget `run_budget_ms(timeout, attempts, delay)` (`jobs.rs:69`); `JOB_MAX_ATTEMPTS=10` (`durable_admission.rs:8`); preflight `effectiveConfig.jobPolicy` (`effective_config.rs:188-199`), interpretation rows (`interpretation.rs:566`).
- **Backoff:** fixed exponential 1 s × 2^(attempt-1), capped 30 s, in SQL: PG `jobs.rs:278` `LEAST(30000,1000*power(2,LEAST(attempt-1,15)))`, MySQL `aip-migrate/src/mysql_jobs.rs:413`. The extension can override the next wait: `ctx.retryLater(reason,{afterMs})` clamped to 1 s..1 h, extending `run_deadline` by the excess (`jobs.rs:260-300`, `MANAGED-EXECUTION.md` 재시도 정책). No jitter, no per-policy base/cap.
- **Classification:** hard-coded `retryable()` in `engine/aip-transport/src/durable.rs:209-212`: `WIRE.WORKER_FAILED | DB_UNAVAILABLE | RETRY_LATER` always; `EXTENSION_ERROR` only if `retry_uncaught`; contract, permission, cost, `EFFECT_UNKNOWN`, deployment change, `EXTENSION_REJECTED`/`RULE_REFUSED` never (`MANAGED-EXECUTION.md` table). MySQL mirror `mysql_jobs.rs:1835-1836` (`retry_unresolved` path maps unresolved effects to `WIRE.EFFECT_UNKNOWN`).
- **DLQ equivalent:** exhausted or permanently failed runs stay `FAILED` with `error`; `aip service jobs list --state FAILED [--operation]` (no payloads, `redrivable` flag = payload retained ∧ no unsettled effect ∧ same deployment, `lib.rs:3633`); `jobs retry --id` requeues **the same run** (same id/key/owner/effect journal, attempt reset, fencing epoch kept; refuses with `WIRE.EFFECT_UNKNOWN` while an effect is unresolved; `jobs.rs:499-540`, `lib.rs:3705-3747`). Messages have a true DLQ (`max_deliveries` → `DEAD`, redrive via message API; `MANAGED-EXECUTION.md:652`). MySQL `jobs list` is explicitly unsupported; `jobs retry` works (JOB-07 decision).
- **Reconciliation / UNKNOWN (must be preserved):** see 3.1: journal states, never resent, `jobs retry` refusal, JOB-07 operator settlement with optional declared `status_lookup` per integration (`LookupRules::classify` only decides unambiguous answers, overlapping rules never decide, `effect_settlement.rs:301-320`; CLI `effect_status_lookup_for` `lib.rs:3960-4000` uses `integration.status_lookup`; doc comment: "the server never calls it on its own and never resends because of it", `lib.rs:1384`). Circuit breaker and outbound rate limit produce *certain-not-sent* retryable failures (`WIRE.CIRCUIT_OPEN`, `WIRE.INTEGRATION_RATE_LIMITED` → journal `FAILED retryableHttp`, `MANAGED-EXECUTION.md:361,379`).
- **Outbox/trigger topics:** a poison row stalls its topic until an operator fixes the cause — "dead 표시는 아직 없다" (`MANAGED-EXECUTION.md:626`). This is a documented gap, not an accident.
- Tests: `crates/aip-execution/tests/{jobs,job_redrive_eligibility,job_fairness}.rs` (e.g. `an_extension_can_choose_the_wait_before_the_next_attempt`), `crates/aip-service/tests/{jobs_cli,job_effects_cli}.rs`, `spikes/spike-v6-transport/tests/job_retry.rs` (**Node/Python Worker — NOT runnable on this host**), MySQL live NOT_RUN.

### 4.2 Acceptance vs gap

Acceptance: "조건·backoff·횟수·오류 분류 및 대사; 기존 UNKNOWN 보장 유지" / proof "실패/재시도·중복·미확정 효과". Capability standard: "job … cancel·retry/DLQ"; INT-02 adds "재시도·멱등·UNKNOWN 대사·취소의 공통 모델" (row `INT-02`, depends on INT-01 and JOB-01). RC-01: "Worker/provider uncertain effect retry semantics end-to-end" remaining.

| Term | Today | Gap |
|---|---|---|
| 횟수 | per-operation/group config, 1..10 | sufficient; no gap except doc/proof |
| backoff | fixed curve in SQL (both adapters) | cannot set base/cap/jitter per policy; thundering herd after a provider outage; cannot match a provider's published retry guidance |
| 조건 | retry only on `retryLater` + infra + optional uncaught | no operator- or definition-level "retry these codes"; HTTP responses with 429/503 are handed to the extension (`ctx.http.call` does not retry, `MANAGED-EXECUTION.md:347`), so every app writes the same `if status==429 throw retryLater(retryAfter)` (`확인 필요` how the provider modules in `product/modules/` do it) |
| 오류 분류 | hard-coded table, documented | no *reported* classification per failed run (exhausted vs permanent vs unknown) — operator must infer from `error`+attempt |
| DLQ | FAILED + `jobs list/retry` | no bulk redrive with a safe guard, no depth/age metric for FAILED-redrivable, outbox topics have no dead marker, MySQL list unsupported |
| 대사 | operator-driven only (decided) | for a fleet of UNKNOWN effects the operator must loop by hand; no automated **read-only** status lookup; any change here touches the decided rule "server never calls it on its own" → founder decision |
| UNKNOWN 보장 | holds (journal, no resend, retry refusal, cancel) | must be protected by tests in every change below (write the tests **first**) |

### 4.3 Recommended design

Keep all decided rules: retry counts/backoff = service config (not definition); no automatic resend of an uncertain effect; settlement is audited and operator-initiated unless the founder says otherwise (D-8).
- **J1 backoff policy in `job_policies` (additive keys):** `backoff: {initial_ms (default 1000, 100..60000), max_ms (default 30000, ≤3600000), multiplier (default 2, 1..4 integer), jitter: "none"|"full" (default none)}`. Omitted = exactly today's SQL. Computed per attempt in the same `UPDATE` as today (`default_wait` expression parameterized; `jitter full` uses `random()` in the DB so a replayed statement stays one decision; MySQL `RAND()`). `retryLater(afterMs)` keeps precedence and its 1 s..1 h clamp. The run's `run_deadline` budget must use the **new worst-case** sum (`run_budget_ms`, `jobs.rs:69`) or a long backoff makes retries born expired — this is the main correctness trap; add a test. Stored on the run at accept time like `max_attempts` (new nullable columns are a schema change on `aip_jobs`; avoid by **not** storing: apply current policy at retry time, and document that an operator change affects pending retries' *wait* only, never attempt count — a semantics note for D-7? No: keep attempts snapshotted as today, backoff read at retry time; call this out in the docs. `확인 필요` whether reading policy at retry time is reachable from `Store::retry_after_state`, which is SQL-only today: the wait expression would need the policy passed as parameters from `durable.rs:2327`.)
- **J2 failure classification report (read-only):** `jobs list` rows gain `failureClass: "exhausted"|"permanent"|"unknown_effect"|"cancelled"|"expired"` derived from `(state, attempt, max_attempts, error, pending)`; JSON-additive, no storage change. Retry classification itself stays in code (the table is contract, documented), with a test that **parses the doc table and the `retryable()` function's outcomes** so they cannot diverge (pattern of the registry parity test).
- **J3 DLQ operations:** `jobs retry --operation X [--since ISO] [--max N]` redrives only `redrivable` FAILED runs, each in its own transaction with the existing per-run lock+unsettled check, returns `{queued, skipped:[{id, reason}]}`; `/metrics` gauges `aip_jobs_failed_redrivable{operation}` and oldest-age. No new state.
- **J4 declarative HTTP retry classification (INT-02):** opt-in per integration `retry: {statuses:[429,503], honor_retry_after: true, max_wait_ms}`: when the provider *answered* with one of those statuses for a declared-idempotent integration, the broker returns a typed retryable failure (same mechanism as `CIRCUIT_OPEN`: journal `FAILED retryableHttp`, same key and digest), and the job is retried with the provider's `Retry-After`. Never applies to a lost/timeout outcome (that is `UNKNOWN` by construction). Needs a decision because it changes what `ctx.http.call` returns to extensions for configured endpoints (ABI-visible behavior): D-8b.
- **J5 reconciliation assist:** `jobs effects list` gains `--lookup` (batch, read-only, prints conclusive/inconclusive per effect without settling) so an operator does one command instead of a loop; **settling stays explicit**. Automatic settlement is the founder question D-8.
- **J6 outbox/trigger dead marker:** needs an infra-schema column/table and changes delivery semantics → D-9; not designed further.

### 4.4 Work packages (JOB-02)

| WP | Scope | Files | New public syntax/config | Risk | Tests | Needs decision |
|---|---|---|---|---|---|---|
| J0 | **UNKNOWN-guarantee regression net + retry matrix on real PG without a Worker:** attempts 1/3/10 exhaust → FAILED + last code; each `retryable()` class (table-driven from the doc table) retries or fails; UNKNOWN/PENDING never retried and never resent; `jobs retry` refused while unresolved, allowed after `settle`; redrive keeps id/key/journal (no duplicate effect); stale lease epoch fenced; `retryLater` clamp; deadline vs backoff budget | new `crates/aip-execution/tests/job_retry_matrix.rs` (pattern `jobs.rs`), extend `crates/aip-service/tests/job_effects_cli.rs` | no | low | real PG17; classification is driven through `store.retry*`/`fail` directly, so it proves the store + CLI contract, **not** the Worker→`durable.rs` settlement path (that needs Worker: `NOT_RUN`) | no |
| J1 | `backoff` keys in `job_policies` (+ validation, effective-config, interpretation rows, preflight), wait expression parameterized in PG and MySQL, budget math | `crates/aip-service/src/triggers.rs` (`JobPolicyConfig` variants), `effective_config/interpretation.rs` rows, small hunks `crates/aip-execution/src/jobs.rs` (`retry_after_state`, `run_budget_ms` callers), `engine/aip-transport/src/durable.rs:2327` call site (hot), `crates/aip-migrate/src/mysql_jobs.rs:406-420` | **yes (service config, additive; defaults = today)** | medium (touches both adapters and the run-budget math) | store tests: exact wait progression for 3 policies, jitter bounds over many draws, cap, `retryLater` precedence, budget never shorter than worst-case sum, old policy JSON untouched (interpretation + `defaults_contract` goldens unchanged), preflight reports source `default|explicit`; MySQL compile-only | no (follows decided "operations in config" + DEFAULT-01 law; review the key names) |
| J2 | `failureClass` in `jobs list` + doc/code parity test for the retry table | `lib.rs` `operator_job_summary` (hot, 1 hunk), new `crates/aip-service/src/job_class.rs`, docs | additive JSON field | low | unit table tests + CLI test | no |
| J3 | Guarded bulk redrive + metrics gauges | `lib.rs` Jobs enum (hot), `jobs.rs` (list query), metrics | yes (CLI flags, 2 metrics) | low-medium | per-run skip reasons; concurrent redrive vs worker claim; unresolved effect skipped | no (operator tool, no wire) |
| J4 | Integration `retry` classification | `crates/aip-execution/src/integrations.rs`, `crates/aip-service/src/lib.rs` `IntegrationConfig` (hot), broker | **yes (config + behavior visible to extensions)** | high | controlled local provider stub: 429+Retry-After retried with provider wait; 503 on a non-declared integration untouched; lost response still `UNKNOWN`; same provider idempotency key each attempt | D-8b |
| J5 | `effects list --lookup` (read-only batch) | `lib.rs` Effects enum | CLI flag | low | stub provider, inconclusive/overlap cases | no |
| J6 | Auto-lookup reconciliation (server-initiated) | new `crates/aip-service/src/reconcile.rs`, ledger operator `system:status-lookup` | **yes** | high (changes a decided invariant) | — | D-8 |
| J7 | Outbox dead marker | infra schema | yes | medium | — | D-9 |

## 5. Founder decision questions (Korean, multiple choice)

Already decided in repo docs and therefore **not** asked: retry counts in service config, not definition; no automatic resend of uncertain effects (JOB-07); settlement is operator-audited; effect journal replays instead of repeating; credential never widens authority (API key = its principal's actor); built-in account vs external token routed by signed-header `kid`; first-party accounts/`kid` rule; compat rule (new facts key only when used); `rate_limit: null` handling; typed refusal/when/default/preset (DEFAULT-BIZ Q1-Q4); workflow `failure failFast|collect`; UNKNOWN step state.
Genuinely open: `OI-X1` (saga), `DD-07` (bulk success unit, status "검증 필요"), tenant-claim `OI-TN2` T2-B (not asked here), and everything below.

**D-1. 신원 공급자(IdP)를 여러 개 받을까요? (AUTH-05)**
지금은 신뢰하는 발급자(issuer)가 하나뿐이고, 서비스가 직접 만든 계정 토큰도 같은 issuer 이름을 씁니다. 그래서 외부 IdP 계정과 내장 계정이 같은 번호 공간을 나눠 씁니다(외부 IdP가 `sub` 값을 사용자가 고르게 두면 내장 계정 id를 그대로 내세울 수 있는지는 확인 필요).
- A (추천): 기존 `auth` 설정은 그대로 두고 `auth.issuers[]`를 더해 여러 IdP를 받는다. 내장 계정은 `accounts.issuer`로 별도 issuer를 쓸 수 있고(권장), 안 쓰면 지금처럼 동작한다. 사용자 연결(principal)은 issuer별로 따로 관리한다. 설정을 안 바꾼 배포는 그대로다.
- B: `auth`를 `identity_providers` 배열로 바꾼다(더 깔끔하지만 기존 설정 파일이 깨진다).
- C: IdP는 하나만 받는다. 여러 IdP가 필요하면 IdP 쪽(예: Keycloak의 계정 연동)에서 합친다. 내장 계정과의 번호 공간 분리만 별도 설정으로 한다.

**D-2. 경로(또는 operation)마다 받을 인증 수단을 제한할 수 있게 할까요? (AUTH-05)**
예: 보고서 내보내기는 직원 IdP와 로그인 세션만, 기계 호출은 API key만. 제한은 더 좁히기만 하고 권한을 넓히지 않으며, 업무 권한 판단(`allow`)은 그대로입니다.
- A (추천): 서비스 설정 `auth.route_policies`로 둔다. 정의(definition)와 실행 지문은 안 바뀌고 환경마다 다르게 쓸 수 있다. 설정이 없으면 지금과 똑같이 동작한다.
- B: 정의 안에 `operation … auth via …`로 쓴다(앱과 함께 버전 관리되지만 지문이 바뀌고 IdP가 다른 환경에서 정의를 고쳐야 한다).
- C: 하지 않는다. 앱은 `allow`만 쓴다(인증 수단은 정책에서 볼 수 없다).
- 하위 질문: 정책이 있는 경로에서 로그인 안 한 호출자(익명)를 기본으로 막을까요? 추천은 "정책이 있으면 익명은 막는다(`anonymous: true`로 허용)"입니다. 단 `allow`가 익명을 허용하는 기존 경로와 충돌하지 않도록 정책이 있는 경로에만 적용합니다.

**D-3. 같은 사람이 여러 IdP로 들어올 때 하나의 계정(actor)에 묶을까요? (AUTH-05)**
- A (추천): 운영자가 명시적으로 연결한다(`principal bind --issuer … --actor …`를 여러 issuer에 대해). 자동 연결은 없다. 단 개인정보 삭제가 "여러 issuer/subject의 모든 저장소"를 아직 다루지 않으므로(기존 미수용 경계), 그 경계를 닫기 전에는 삭제가 필요한 배포에서 쓰지 않는다고 문서로 못박는다.
- B: IdP별로 "검증된 이메일이 같으면 자동 연결"을 옵션으로 둔다(편하지만 잘못 설정한 IdP로 계정 탈취가 가능해진다).
- C: 연결하지 않는다. IdP마다 별개 계정이다.

**D-4. 일괄 처리에서 일부가 실패하면 어떻게 할까요? (BIZ-02 / DD-07)**
지금 동기 일괄은 "전부 성공 또는 전부 취소"이고 첫 실패만 알려 줍니다. 실제 이식 앱의 일괄 전이 56개 중 49개는 1건짜리입니다.
- A (추천): 전부-또는-전무를 유지하고, 호출자가 요청하면(`report: "all"`) 실패한 대상을 한 번에 모두 알려 준다(권한 없는 대상은 여전히 구분되지 않음). 여러 단계 작업(workflow)의 `collect`에는 실패 항목 코드 목록(`step.failures`)을 더한다. 기본 동작과 기존 정의의 결과는 바뀌지 않는다.
- B: A에 더해 항목별 성공/실패를 따로 처리하는 `partial` 모드를 옵트인으로 만든다(성공 단위가 바뀌고 저장 결과·감사·MySQL이 모두 커진다).
- C: 문서로만 정리하고 코드는 그대로 둔다.

**D-5. 실패 후 보상(saga)을 정의에 쓸 수 있게 할까요? (FLOW-02 / OI-X1)**
- A (추천): 단계에 `compensate <작업> with {…}`를 선언한다. 워크플로가 실패하거나 취소되면, 앞서 성공한 단계의 보상 작업을 거꾸로 하나씩 실행한다. 보상도 일반 job이라 재시도·중복 방지·기록이 그대로 적용된다. 결과를 모르는(UNKNOWN) 단계를 만나면 자동으로 보상하지 않고 멈춘 뒤 운영자가 확정하면 이어 간다.
- B: 정의에는 넣지 않는다. 보상용 workflow를 앱이 따로 시작하는 패턴을 문서로 안내하고 운영 도구만 보강한다.
- C: 복구 루프까지 갖춘 자동 saga 엔진(옛 설계 문서의 방식)을 만든다. 범위가 크고 UNKNOWN 판정 책임이 커진다.

**D-6. 보상의 상태 기록과 운영 방식 (FLOW-02, D-5 A를 고른 경우)**
- A (추천): 기존 단계 상태 제약은 그대로 두고 보상 전용 기록 표를 새로 더한다(보상을 선언한 배포에서만 생김). workflow 결과 코드는 기존(`WIRE.JOB_FAILED`/`WIRE.EFFECT_UNKNOWN`)을 유지하고 상태 응답에 `compensation` 항목만 추가한다. UNKNOWN 확정 뒤 보상 재개는 운영자 명령으로 한다. 사용자가 직접 취소해도 보상을 실행한다.
- B: 새 상태(`COMPENSATING`/`COMPENSATED`…)를 기존 단계 상태 제약에 추가한다(표현은 직관적이지만 기존 표의 제약을 바꾸는 스키마 변경이다).
- C: 취소는 보상하지 않고 실패만 보상한다.

**D-7. (JOB-02) 재시도 대기 시간(backoff)을 설정으로 바꿀 수 있게 할까요?**
이미 결정된 대로 정의가 아니라 서비스 설정(`job_policies`)에 두며, 생략하면 지금의 1초→30초 두 배 곡선 그대로입니다. 확인하고 싶은 것은 키 이름과 기본 무작위 분산(jitter) 여부입니다.
- A (추천): `backoff {initial_ms, max_ms, multiplier, jitter}` 추가, jitter 기본 꺼짐(지금과 같음).
- B: A에 더해 jitter를 기본 켠다(장애 뒤 몰림은 줄지만 기존 동작이 바뀐다).
- C: 하지 않는다.

**D-8. (JOB-02) 결과를 모르는 외부 효과를 서버가 스스로 조회해서 확정하게 할까요?**
지금은 운영자가 `settle --lookup`을 직접 실행할 때만 공급자에게 상태를 묻고, 서버는 스스로 묻지 않으며 다시 보내지도 않습니다(JOB-07 결정).
- A (추천): 현행 유지. 운영자용 일괄 조회만 추가한다(`effects list --lookup`, 확정은 명시적으로).
- B: 통합(integration)별 옵트인으로 서버가 일정 시간 뒤 읽기 전용 상태 조회를 하고, 결론이 분명할 때만 기록(운영자 표시 `system:status-lookup`)한다. 재전송과 재처리는 하지 않는다.
- C: B에 더해 "적용 안 됨"으로 확정되면 자동 재처리까지 한다(중복 위험을 공급자의 멱등 지원에 맡긴다. 기존 결정과 충돌하므로 비추천).

**D-8b. (JOB-02 / INT-02) HTTP 응답 코드로 재시도 여부를 선언할 수 있게 할까요?**
지금은 429/503 같은 응답을 확장 코드가 받아서 `retryLater`를 직접 던집니다.
- A (추천): 통합별 옵트인 `retry {statuses, honor_retry_after}`. 공급자가 응답한 경우(429, Retry-After)에만 적용하고, 응답이 유실된 경우는 계속 UNKNOWN이다. 같은 멱등 키로 재시도한다.
- B: 하지 않는다(현행, 앱이 코드로 처리).

**D-9. (JOB-02) 계속 실패하는 outbox/trigger 행을 "dead"로 표시할까요?**
지금은 그 행 때문에 해당 topic 전체가 운영자가 고칠 때까지 멈춥니다.
- A: N회 실패하면 그 행만 dead로 옮기고 나머지는 진행, 운영자가 다시 넣을 수 있게 한다(인프라 스키마에 표시 열 추가, 전달 의미 변경).
- B (추천, 지금은): 동작은 그대로 두고 멈춘 topic을 지표와 CLI로 보이게만 한다. dead 표시는 실제 필요가 확인된 뒤에.

## 6. Ranking (product impact ÷ risk) and what can start now

Scores are my judgment, 1-5; the ratio is only for ordering. Risk includes hot-file conflict with Dot and the chance of breaking a decided invariant.

| Rank | Area | Impact | Risk | Ratio | Why | Can start without a founder answer |
|---|---|---|---|---|---|---|
| 1 | **JOB-02** | 4 | 2 | 2.0 | Most of the contract already exists and is documented; the visible gaps (configurable backoff, classified failure report, guarded bulk redrive, proof matrix) are additive service-config/CLI work that follows decisions already made. The UNKNOWN guarantees are protected by writing J0 first. | **Yes: J0, J1, J2, J3, J5.** J4 needs D-8b, J6 needs D-8, J7 needs D-9. |
| 2 | **BIZ-02** | 3 | 2 | 1.5 | Primitives and limits exist and real apps barely need more; value is a proven, documented failure contract plus item-level reporting. | **Yes: B0, B1.** B2/B3 need D-4. B4 not recommended. |
| 3 | **AUTH-05** | 5 | 4 | 1.25 | Highest product value (P0, "앱별 인증 서버 불필요"), but a security-critical verifier, a namespace-confusion finding, hot transport files and a privacy boundary already marked unaccepted. | **Yes: A0 (equivalence matrix + characterization), A1a (internal refactor, no config change), A5 only if a container runtime works.** A1b, A2 need D-1; A3 needs D-2; A4 needs D-3. |
| 4 | **FLOW-02** | 5 | 5 | 1.0 | Saga is the marquee P0, but `OI-X1` is open, two hosts, schema table, Worker-dependent end-to-end (NOT_RUN here), and overlaps Dot's BLOCKED native-workflow design. | **Only F0** (characterize the existing failure/UNKNOWN contract). F1-F4 need D-5/D-6. F5 BLOCKED_ENV. |

Suggested order for one supervisor with parallel owners: J0 ‖ B0 ‖ A0 first (all test-only, disjoint files), then J1/J2/J3 ‖ A1a ‖ F0, then decisions unlock B2/B3, A1b/A2/A3, F1-F3. Each is "partial" evidence; none moves a row to DONE by itself (AUTH-05 needs A5 real IdP, FLOW-02 needs F5 real provider, JOB-02 needs a Worker-executed end-to-end, BIZ-02 needs live MySQL for the adapter clause).

## 7. Coordination / overlap map

- **CL-AUTH (local Claude, INTEGRATED)** claims `pg_accounts*.rs`, `accounts_config`, `api_keys.rs`, SDK accounts for AUTH-01..05; A2 edits its files (`accounts_config.rs`, `accounts_cli.rs`, `pg_accounts.rs`) → must be the same owner or coordinated; A0 is new test files only.
- **Dot, AUTH detached trust review** (`43e7dddc…`, "scoped short-lived machine/session read proof code… public issuance/trust/storage/tenant/durable decisions necessary"): overlaps A3 conceptually (credential kinds, machine proof). "Pending founder auth lifecycle choice". Do not design a second machine-credential type; A3 only **restricts** existing kinds.
- **Dot, NATIVE-REST/WORKFLOW (BLOCKED_DECISION)**: worker-free durable native workflow scheduled effects. FLOW-02 F2/F3 must not invent a native step executor; leave the step kind open and reuse theirs when decided. JOB-02 store-level tests are unaffected.
- **Dot, PG-MAINTENANCE-SERIALIZATION / FORMAL-SDK-TEST-OWNERS**: moving SDK tests to formal owners (`product/tests`); new SDK tests for B2/B3 should be authored as formal neutral suites, not historical app-shaped ones.
- Hot files (from COMMON-BRIEF): `crates/aip-service/src/lib.rs`, `engine/aip-write/*`, `engine/aip-transport/src/{lib,server,durable,…}.rs`, `engine/aip-codegen/*`, `sema.rs`, `effective_config.rs`. Each WP above puts logic in a new file and names the unavoidable hunk. Touch order suggestion for the serial merges: `effective_config/interpretation.rs` rows (J1, A1b), then `aip-auth/lib.rs` (A1a→A1b), then `aip-transport` (A3, B2), then `durable/workflows.rs` (F3).
- Verification-debt rules from `AGENTS.md`: one retained toolchain compile, grouped focused tests, own PG17 cluster per track on an assigned port, no full release suite, no publication.

## 8. PRINCIPLES gate (per area, brief)

1. **Fewer app-written backends:** AUTH-05 removes app auth gateways for multi-IdP and credential-kind routing; JOB-02 removes repeated retryLater/backoff code; BIZ-02 removes per-app bulk error aggregation; FLOW-02 removes hand-written undo. 2. **Caller freedom vs authority:** nothing here lets the caller choose actor, issuer trust, route policy, retry or compensation; all are server config/declaration; narrow-only for route policy. 3. **Server authority:** the unverified-`iss` peek selects a verifier, it never trusts; compensation and retries run under the stored grant and re-check principal state. 4. **Nothing silent / verifiable:** every new refusal has a cause class; every new config key has an interpretation row and a preflight report. 5. **UNKNOWN preserved:** J0/F0 write the regression net before any change; no design here resends, retries or compensates an unresolved effect. 6. **TS/Python parity:** B2/B3/F4 SDK parts go through opt-in sidecars; frozen default generator bytes unchanged. 7. **Means-as-ends:** no new IR; facts stay the contract; route policy and backoff are config, not language.

## 9. Unverified / `확인 필요`

- Whether the Docker daemon is usable on this host for the Keycloak smoke (binary exists at `/opt/homebrew/bin/docker`; not probed). Without it A5 is BLOCKED_ENV.
- Exploitability of the accounts/IdP `(issuer, subject)` collision (needs an IdP that lets a user choose `sub`; account ids are random uuids, `pg_auth.rs:62`). A0's characterization test is meant to settle the facts.
- Exact server dispatch site for the route policy check and whether `Session` can carry `credential` without touching hot `engine/aip-transport/src/lib.rs` beyond one hunk; how `KeyState`/`refresh` (`aip-auth/src/lib.rs:329-339`) splits per issuer.
- Whether backoff policy can be read at retry time from `retry_after_state` (SQL-only today) without a new `aip_jobs` column; MySQL twin details (`mysql_jobs.rs:406-420`, `mysql_service` jobs).
- How provider modules in `product/modules/` and the effect journal treat 429/5xx responses today (affects D-8b option A's exact scope).
- Whether an `plan-docs/alignment` decision already closed OI-X1 (I read decisions/ and DECISIONS.md only); whether `docs/design/05-execution-model.md` (PoC-era) still binds.
- Assertion-level coverage of the existing bounded-many/bulk/concurrency native tests; "bulk 55 items, 49 of size 1" is derived from the DEFAULT-BIZ audit's grep counts (40+16 apply lines, 34+15 with `maxRows 1`), not re-counted.
- MySQL live behavior for everything above (NOT_RUN by environment); MySQL `jobs list` unsupported.
- All `.aip`/JSON examples are illustrative and not compiler-checked; line numbers drift.
