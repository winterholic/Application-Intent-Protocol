# AIP design audit 2: next open checklist items (read-only, 2027-01-02)

Method: read `docs/PRINCIPLES.md`, the 103-row checklist (`plan-docs/1.0-product-standard/04-IMPLEMENTATION-CHECKLIST.md`), `ACTIVE-PACKAGES.md` (Dot rows and the
"Local Claude packages" table), `03-CAPABILITY-STANDARD.md`, the RC-01 gap audit (`evidence/RC-01-current-103-acceptance-gap-audit-2026-12-31.md`),
`git log --oneline -200` on main (HEAD `4d056212` at read time), the previous audit `/Volumes/Backup/projects/aip/cl/design-next-areas.md`, and then the code.
Nothing was built or run; no file in the repo was edited. Every `.aip`/JSON example below is **not compiler-checked**. Line numbers drift (Dot pushes every few minutes), so
function and constant names are given next to them. `확인 필요` marks a claim I did not verify.

Format follows design-next-areas.md: sec. 0 facts, sec. 1 selection, sec. 2-7 one section per item (exists / acceptance vs gap / design / work packages), sec. 8 founder
questions (Korean, multiple choice), sec. 9 ranking, sec. 10 coordination, sec. 11 unverified.

## 0. Facts that shape every item

- Product path only: `engine/aip-definition`, `engine/*`, `crates/aip-{service,migrate,auth,execution}`, SDKs in `product/sdk`, `product/python`. PoC crates (`aip-syntax`, `aip-sema`) are not touched.
- **Compatibility rule (decided, DEFAULT-BIZ Q1-Q4):** a facts key appears only when its syntax is used; existing definitions keep digest and canonical fingerprint (gate:
  `spikes/spike-v5-sdk/tests/{canonical_golden,language_compat_golden,legacy_fingerprint_golden}`). Service-config additions follow the DEFAULT-01 law: omitted key = today's behavior, every
  new key gets a row in `crates/aip-service/src/effective_config/interpretation.rs` (registry-parity test), frozen `service-defaults-v1.json` unchanged for old keys.
- **Five authoring forms** for anything that is definition syntax: A (`.aip` text), E.ts / E.py (embedded `aip` block, static literals only, `engine/aip-definition/src/extract.rs`),
  H.ts / H.py (host-literal object mapping, `hmap.rs` + `hlit.rs`). Precedents for a new syntax in all five forms with a parity test: `crates/aip-cli/tests/{default_create_forms,preset_forms}.rs`,
  CL-WP5/6 (`branch_effect.rs`, `branch_step.rs`), CL-SAGA-P4 (`compensate_step.rs`). Service-config items have no forms.
- **Host limits that decide what "real proof" can mean here** (same as audit 1): the isolated Worker does not start on this host, live MySQL is NOT_RUN, supported browser NOT_RUN. Every
  package below says which of its proofs are reachable with real PostgreSQL 17 + real `aip service serve` and **no Worker**, and which stay NOT_RUN. Two of the six items (DATA-04, FLOW-03)
  are designed so that their core proof is Worker-free.
- Two adapters: PG and MySQL. New behavior that cannot be proven on MySQL here follows the repo pattern "PostgreSQL first, MySQL compiled and refused explicitly, live MySQL NOT_RUN" (CL-WP4/5/6,
  CL-RETRY-STATUS, CL-SAGA).
- New Rust files in formal-build crates may need a reviewed formal-source-profile delta (`tools/formal-source-profiles/*.json`, Dot FORMAL-BUILD-SOURCE row; Socket.IO row says "New formal module
  needs reviewed profile delta"). `확인 필요` whether each new file below triggers it; the first package of each item should run the profile check once.

## 1. Selection

Rows that are `IN_PROGRESS` in the checklist or named in `ACTIVE-PACKAGES.md` / recent commits are excluded (AUTH-01..05, SEC-01..04, DEFAULT-01..04, BIZ-01..04, FLOW-01/02, JOB-01/02/03,
HTTP-01/02/03/05/06, DATA-02/03/05/06, FILE, RT-01/03, EXT-01/04, SDK, AI-01..03, DX, CL-OPS items J2/J3/MySQL parity/erase e2e, Dot NATIVE-REST and worker-free scheduled effects). What is left are the
`BASELINE_REVIEW` rows. In founder priority order:

| Priority | Open rows (BASELINE_REVIEW) | Chosen | Why / why not |
|---|---|---|---|
| (1) common engine | **LANG-02 P0**, ARCH-04 P0 | **LANG-02** | ARCH-04 (PoC crates out of the release closure) is cleanup owned by the CLEAN/ARCH lane, not a design item. |
| (2) declarative defaults/composition | none open (DEFAULT-* all IN_PROGRESS) | **DATA-04** (composition of existing effect grammar) | DATA-04 is really "internal write composes with defaults/`when`/`require`"; see sec. 3. |
| (3) auth / user mgmt | none open; all AUTH rows are CL-AUTH / CL-IDP / CL-AUTHNET. Known residue inside those rows (`product/ACCOUNTS.md` "남은 것"): MFA, social login, email change, in-session password change, user delete, MySQL accounts | none | Owned by CL-AUTH rows; not proposed here. Only mentioned so the founder sees it. |
| (4) data/business logic | **DATA-01 P0**, **DATA-04 P0**, DATA-07 P1, DATA-08 P1 | **DATA-01**, **DATA-04** | DATA-07/08 are P1 and DATA-08's hard part (bulk report) was just closed by CL-BIZ2; re-audit after DATA-04. |
| (5) durable exec / integrations | **HTTP-04 P0**, **INT-01 P0**, FLOW-03 P1, FLOW-04 P1, JOB-04 P1, CACHE-01..03 P1, RT-02/04 P1, INT-03..05 | **HTTP-04**, **INT-01**, **FLOW-03** (+ FLOW-04 as a decision) | P0 first. FLOW-03 is the highest-value P1 (no way to express quorum today) and FLOW-04 decides whether it is usable. CACHE is decision-blocked on a server-cache contract, JOB-04/RT-02 need long soak/real reconnect environments. |
| (6) AI / DX | AI-04 P0 (needs independent-model benchmark infra), OPS-01 P0 (deploy preflight, overlaps Dot's formal-build/OPS-04 lane), EXT-02 P0 (host-blocked, Worker isolation) | none | Not designable as product work on this host; BENCH-03/RC rows are verification, not design. |

Six items: LANG-02, DATA-04, DATA-01, HTTP-04, INT-01, FLOW-03. Sec. 2-7 in the order (1), (2), (4), (4), (5), (5), (5).

---

## 2. LANG-02 (P0) one definition for types and errors across server / SDK / Worker

Acceptance (`04-IMPLEMENTATION-CHECKLIST.md` LANG-02): "서버/SDK/worker의 타입과 오류를 공통 정의에서 파생"; proof "roundtrip/negative/golden".

### 2.1 What exists
Errors
- A wire registry exists: `engine/aip-transport/src/wire_codes.rs` (class + retry per code; header comment at the top says `spec/wire-errors.md` is generated from it and `tests/wire_codes.rs` scans
  the sources so no code can be added without an entry). Definition diagnostics have their own registry `engine/aip-definition/src/codes.rs`; `aip explain-code` reads both;
  `aip diagnostics --area wire --json` prints the wire registry.
- The **consumers do not derive from it**. The TS SDK hard-codes `UNSETTLED` and `NOT_EXECUTED` sets (`product/sdk/transport/transport.ts:330,333`), the Python SDK hard-codes the same two
  (`product/python/aip_sdk/__init__.py:63,67`), the job engine hard-codes the four codes it retries (`engine/aip-transport/src/durable.rs:223-226`, `retryable()`; MySQL equivalent `확인 필요`).
  `product/tests/wire-error-retry-parity.test.mjs` pins them to the registry by regex-extracting the literals (lines 40-43) — a parity test standing in for derivation. Its header says it
  outright: "The clients and the job engine hard-code their own reading of it."
- 1.0 set frozen: `product/tests/fixtures/wire-error-codes-1.0.json`.

Types
- The type grammar (`Text`, `Int`, `Int64`, `Float`, `Decimal<p,s>`, `List<T,n>`, `Record<…>`, `Enum<…>`, `Ref<…>`, `Id<…>`, trailing `?`) is parsed/validated in **four hand-written
  places**: Rust `engine/aip-definition/src/sema.rs:23` (`Ty`) + `:53` (`show`), `engine/aip-read/src/scalar.rs:115-121` (`valid_int64`, `valid_float`, `valid_list`, `valid_record`) reused by
  `engine/aip-worker/src/lib.rs:611`, codegen `engine/aip-codegen/src/canonical.rs:107` (`Base`), TS `product/sdk/transport/transport.ts:167` (`validScalar`, case `"Int64"`), Python
  `product/python/aip_sdk/__init__.py:491`. The Node/Python Worker libraries (`engine/aip-worker/workers/worker.mjs|py`, `aip_ctx.py`) do **not** parse types: the Rust host validates and the Worker
  keeps the payload spelling, so Worker type drift is not a risk today (this is why the Worker part of LANG-02 is small).
- Evidence for known divergence: RC-01 row "LANG-02 … Normal generated bindings/receipts and shared type/error behavior across all server/SDK/Worker paths remain"; SDK-01 row (Time/Url `never`,
  strict pyright private-import failures). Dot's EXT-01 local author-types work (`PRODUCT-local-worker-author-contract-WIP`) already covers the Worker authoring types: **do not duplicate it**.

### 2.2 Gap
No single machine-readable source for (a) the write-outcome classification of a code (not executed / unsettled), (b) job auto-retry eligibility, (c) scalar type domains. Three parity tests or
ad-hoc checks replace derivation; a new code or type must be edited in 3-5 places, and the parity test only finds the drift after the fact.

### 2.3 Recommended design (no new syntax, no wire change)
1. Add one field to each registry entry in `wire_codes.rs`: `write_outcome: NotExecuted | Unsettled | None` (and optionally `job_retry: bool`). The field is **derived-consumer data**; it is
   emitted by `aip diagnostics --area wire --json` and `spec/wire-errors.md` (additive; the frozen 1.0 fixture compares class+retry, so adding a field changes neither).
2. A generator step (same style as the existing generated reference docs, `crates/aip-cli/tests/reference_docs.rs`) writes `product/sdk/transport/wire-outcomes.generated.ts` and
   `product/python/aip_sdk/_wire_outcomes.py`. `transport.ts:330/333` and `__init__.py:63/67` import them. The SDK behavior is byte-identical (assert: generated sets equal the current literals in
   the first commit, then delete the literals). The regex-parity test becomes a drift test (regenerate and compare).
3. `durable.rs:223` reads a generated `const JOB_RETRY: &[&str]` from the same registry instead of the literal; the parity test "codes the job engine retries are `later`" becomes a compile-time fact.
4. Types: one `spec/canon/scalar-vectors.json` — rows `{type, value, wire: "decimal"|"safe", valid, canonical?, code?}` covering `Int`, `Int64` (2^63-1, -2^63, 2^53+1, leading zeros, "+1", "-0"), `Float`
   (-0, 1e308, NaN/Infinity refusal, string refusal), `Decimal<p,s>`, `Time`, `Date`, `Url`, `Email`, `List<T,n>` bound, `Record<…>` missing/null/extra, enum, id (numeric/uuid, both wires). Each of the four
   implementations runs the same vector file (Rust unit test in `scalar.rs`, TS test, Python test, codegen golden). Divergences the vectors find are product bugs, fixed as found.
   Differential testing, not code generation of validators: validators stay idiomatic per language.

### 2.4 Work packages (one Sonnet track each)
| WP | Scope | Files / hot files | Public contract | Risk | Proof |
|---|---|---|---|---|---|
| L1 error derivation | steps 1-3 above | `wire_codes.rs`, `spec/wire-errors.md` (generated), `durable.rs` (lines ~223 only), `transport.ts` (330-333 only), `__init__.py` (63-67 only), new generated files, `wire-error-retry-parity.test.mjs`. Hot: `transport.ts`, `__init__.py` are large and shared with CL-SDK-AUTH2 and Dot SDK rows — touch only the two set literals | No (behavior identical; registry gains an additive field) | Low | `cargo test -p aip-cli --test codes --test error_codes --test reference_docs`, `node --test product/tests/wire-error-retry-parity.test.mjs product/tests/failure-contract-parity.test.mjs`, plus the existing real-PG SDK write-unsettled tests (`확인 필요` exact file: `product/tests/*unsettled*`). No DB needed for L1 itself |
| L2 type vectors | step 4; fix what it finds | new `spec/canon/scalar-vectors.json`, tests in `engine/aip-read/src/scalar.rs`, `product/tests/`, Python tests; fixes (if any) in `transport.ts:167-` and `__init__.py:491-` | No, unless a divergence fix changes an accepted value: then list each one in the evidence file and default to **the Rust/server reading** | Low-medium (may surface real SDK bugs) | Vector run on all four; negative control (flip one vector, see it fail); installed SDK TS + Python roundtrip on real PG for the value classes that differ |
| L3 (optional) client/operator code families | same registry treatment for `CLIENT.*` (`spec/client-errors.md`) and operator codes (`crates/aip-cli/src/operator_codes.rs`) | those files | No | Low | existing `explain-code` coverage tests |

Start now: L1 and L2 need no founder decision. L1 first (smaller, unblocks L3).

---

## 3. DATA-04 (P0) server-owned internal write without Worker code

Acceptance: "공개 create 없이 허용된 업무/extension에서 생성, 공개 경로 거부" / proof "각 applicable ingress/SDK/job/worker 경로 검증". Capability standard (`03`): 쓰기 — 내부 전용 create.
AGENTS guard: "app-specific gateway or extension code for ordinary requirements is a product gap, not automatic DONE".

### 3.1 What exists
- Public create is opt-in: a resource without `expose create` cannot be created over `/apply`, REST alias, compose, bundle (refusal pinned by the native tests in
  `DATA-internal-default-composition-postgres-2026-12-31.md`, `DATA-04-06-copied-text-varchar-coercion`). Internal creation exists in exactly two forms:
  1. a transition **effect** `create R [when …] { f = v }` (`syntax_card.rs` "transition effect / create") — needs an existing parent row and a public or `internal` transition target;
  2. a **Worker extension**: `extension write|job … access create.R` (`syntax_card.rs:260-262`) calling `ctx.data.create` (stable ABI, `product/EXTENSION-ABI.md:47,59,111`). Host handler:
     `engine/aip-transport/src/durable.rs:2859` (`"create" =>`), request builder `engine/aip-worker/src/write.rs:1038` (`job_create_request`).
- `operation job` **requires** a Worker implementation unless it is a workflow: `sema.rs:3570` (workflow operation must be `effect none` with no `implementation`), `sema.rs:4250/4311`
  ("extension에 deadline·implementation 필요"), `sema.rs:4241` (`internal` only on write extensions). So a webhook (`webhooks[].operation`, `crates/aip-service/src/triggers.rs:230`),
  schedule, outbox or message handler can only start an `operation job` that runs Worker code.
- Cross-path test harness already on main: `crates/aip-cli/tests/cross_path_matrix*` / `product/tests/manual/cross-path-matrix-native.test.mjs` (CL-WP7, 11 paths x 2 domains x 5 items).

### 3.2 Acceptance vs gap
| Acceptance term | Today | Gap |
|---|---|---|
| no public create | yes | — |
| allowed business/extension creates | only Worker extension or transition effect | "webhook payload → new row", "nightly job → new row", "workflow step → new row" each need a Node/Python Worker file. That is exactly the repeated app code the product exists to remove (PRINCIPLES #1). |
| every ingress refuses / every internal path reuses | no matrix for the internal-only-create item (CL-WP7 did not include it); RC-01: "Full applicable public-refusal/internal-reuse across job/worker/SDK/provider ingress still absent" | verification gap |

### 3.3 Recommended design (needs founder approval: new syntax)
Reuse the **existing effect grammar** as a server-owned job body instead of a new concept:

```aip
# not compiler-checked
operation job recordPayment {
  input  { provider: Text(1..40); ref: Text(1..80); amount: Decimal(12,2); orderId: Order.Id }
  effect db
  deadline 5s
  do {
    create Payment when input.amount > 0 { provider = input.provider; ref = input.ref; amount = input.amount; order = input.orderId }
    update Order where id = input.orderId { status = PAID }
  }
}
```
- `do { … }` takes exactly the transition-effect items (`create`, `update`, `update many … maxRows`, `delete`, `notify`), with `when`, field `default` (CL-WP3), value sources `input.<f>` / literal.
  No `this` (there is no parent row); `update/delete … where f = input.x` is the existing child/target form. Resources touched become the operation's implicit data grants (no separate `access`).
- **Runtime = the same host op a Worker would have asked for.** The job lease executor compiles `do` into the sequence of `data.create` / `data.apply` requests and runs it through the
  existing handler (`durable.rs:2859`, builder `write.rs:1038`) inside the same transaction, effect journal, idempotency key, retry/`UNKNOWN` rules and `require`/typed-refusal (CL-WP4) that
  already apply to Worker jobs. No new transactional semantics; `BIZ-04` atomicity is inherited.
- It composes everywhere an `operation job` already works: webhook/schedule/outbox/message triggers, `ctx.jobs.run` nested, workflow `step` (`with { … }` fills `input`), saga `compensate` target
  (a declarative undo), SDK `jobs.enqueue`. No SDK or wire change (job call is unchanged).
- Compatibility: `do` is new syntax; facts gain a `body` key on an operation **only when `do` is present**; existing definitions byte-identical. Five forms: A/E.ts/E.py/H.ts/H.py, H needs an
  effect-item object mapping like CL-WP5's.
- Refusals at definition time: `do` with `implementation`, `do` on `operation read|stream`, `do` + workflow, `do` referencing an `encrypted` field on the MySQL path (existing encrypted-job-write
  refusal at `durable.rs:2608` is the model), unbounded `update many` (already requires `maxRows`).
- MySQL: compile the body and refuse at preflight with a stable code (recommended; matches the effect-`when` MySQL caveat, `a5831601`). Live MySQL NOT_RUN.

### 3.4 Work packages
| WP | Scope | Files / hot files | Public contract | Risk | Proof |
|---|---|---|---|---|---|
| D0 verification matrix (no decision needed) | internal-only create item x the 11 CL-WP7 paths plus webhook/schedule/outbox; public refusal + internal reuse with today's Worker path | new test next to `cross_path_matrix*`, new fixture domain; no product code | No | Low | real PG + `aip service serve`; Worker cells NOT_RUN on this host and marked so; public-refusal cells real |
| D1 definition layer | `do { … }` in five forms, sema checks, facts `body`, syntax card, codes + `explain-code` entries | new `engine/aip-definition/src/job_body.rs` (precedent `branch_effect.rs`); hunks in `parser.rs`, `ast.rs`, `hmap.rs`, `sema.rs` (operation section ~3500-3650, **hot, 5026 lines**), `syntax_card.rs`, `codes.rs`; `crates/aip-cli/tests/job_body_forms.rs` | **Yes** (syntax + facts key) | Medium (sema.rs shared) | `cargo test -p spike-v1-fixture` (51 lib), forms parity test, golden/fingerprint gate unchanged, `cargo test -p aip-cli --test codes --test reference_docs`, syntax card regeneration |
| D2 runtime | execute `do` through the existing host op, PG first | `engine/aip-transport/src/durable.rs` (**hot**), `engine/aip-worker/src/write.rs`, `engine/aip-write` (reuse only); MySQL: `crates/aip-service/src/mysql_jobs.rs` refusal (CL-OPS touches this file: coordinate) | No beyond D1 | Medium-high (lease path) | real PG: webhook → row with **no Worker process**; retry replays journal (no duplicate row); `UNKNOWN`/commit-loss cases reuse `tests/durable_job_commit_loss.rs` patterns; rollback on a failing later item; refusal via `require`; public create still refused |
| D3 composition + docs | workflow-step and compensate targets, SDK catalog shows body, matrix cells, `product/MANAGED-EXECUTION.md` + `FEATURE-CATALOG.md` entry | tests, docs, `product/tests/cross-path*` | No | Low | matrix D0 re-run with the Worker cells now covered by the body path (Worker-free, so real here) |

Risk to state plainly: `do` must not become a second way to write transitions with weaker policy. The design keeps it a *job body*: it runs as the job principal through the same admission,
`allow` and row policy, exactly as `ctx.data.create` does for a Worker.

---

## 4. DATA-01 (P0) stored Int64 / Float (List / Record later)

Acceptance: "저장 Int64/Float/배열/객체의 필요 범위와 의미 확정; 안전한 직렬화, 검증" / proof "실DB/HTTP/TS/Python 경계 roundtrip".

### 4.1 What exists
- Stored field types are closed: `sema.rs:393` `type_of` accepts only Id/Text/Email/Url/Time/Date/Int/Decimal/Bool/Json/enum/resource; `sema.rs:459` `field_tt` mirrors it and falls through to `Ref`.
  `product/SUPPORT.md:28`: "저장 필드에 Float·Int64 없음"; `product/LIMITS.md:191` says the same and that TS throws `CLIENT.PROTOCOL_ERROR` above ±(2^53-1) for plain `Int`.
- **Everything except the stored mapping already exists** at the DTO layer: `sema.rs:509-520` (`params_with_lists`) resolves `Int64`/`Float`/`List`/`Record` for operation and extension I/O and
  already has the collision rule ("Do not reinterpret an existing resource or enum named Int64 or Float"); `aip-codegen/src/canonical.rs:107` `Base::Int64|Float`; TS `transport.ts:167`;
  Python `__init__.py:491`; `aip-read/src/scalar.rs:115-121`; `aip-worker/src/lib.rs:611`. Wire: Int64 = canonical decimal string, Float = finite binary64 JSON number.
- Physical mapping is one function pair: `crates/aip-migrate/src/lib.rs` `backfill_cast` (~956) and `physical_type` (~973) (`"Int" => bigint`, no Int64/Float arm), plus write binding in
  `engine/aip-write/src/lib.rs` (Decimal handling near 2398/2626/2653), read projection/filter/order in `engine/aip-read` (`scalar.rs`, `plan.rs`), adoption of existing columns
  `crates/aip-migrate/src/external.rs:199` region, MySQL `mysql_write.rs`.
- The baseline is measured: `product/tests/manual/ordinary-storage-model-baseline.py` (8/8 assertions per `evidence/DATA-BIZ-ordinary-open-contract-decisions-2027-01-01.md`): four stored declarations
  (`Int64`, `Float`, `List(Int,4)`, `Record(value:Text)`) refuse with `DEF.INVALID_DEFINITION` / `DEF.UNKNOWN_TYPE`; both ID wires preserve accepted `Int64`/`Float` *resource/enum references*.
  That evidence says "do not simply copy the DTO scalar match into field type resolution" — the collision rule below is the answer to that warning.

### 4.2 Gap
Ordinary requirements that need a 64-bit counter/ID-like number exact on every wire (order numbers, byte counts, ledger sequence), or a measured float (sensor reading, ratio, score), cannot be a
stored field. `Int` is int64 on the server but unsafe over 2^53 in TS; `Decimal` is not a float. Apps work around with `Text` or `Decimal(38,0)`.

### 4.3 Recommended design (needs founder approval: new public type names and wire)
- **Syntax:** reuse the reserved names `Int64` and `Float` in field position. Resolution order: user-declared enum/resource of that name first (unchanged meaning, so every existing definition
  keeps its digest), then the builtin. Previously an undeclared `Int64`/`Float` field was `DEF.UNKNOWN_TYPE`, so no *successful* existing definition can change meaning. Same precedent in the
  same file (`sema.rs:509-515`). Add a dev advisory when a user enum shadows a builtin name.
- **Facts:** the type string is already `"Int64"` / `"Float"` in facts descriptors; a field carries it only when declared. No key appears otherwise.
- **Int64:** PG `bigint`; wire canonical decimal string on both ID wires, independent of the ID wire choice (pure value, not identity); range constraint `Int64(lo..hi)` optional, same as `Int`
  (`DEF.BAD_RANGE`); filters `=`, `<`, `>`, ranges, `order`, keyset cursor as canonical string; `sum`/`min`/`max`: `min`/`max` stay Int64, `sum` is refused in the first slice
  (overflow semantics need a decision; `Decimal(38,0)` remains the exact-sum type).
- **Float:** PG `double precision` with `CHECK (col = col AND col NOT IN ('Infinity','-Infinity'))` (refuse NaN/±Inf in the database too, since adopted or external writers exist); wire JSON
  number; `-0` canonicalised to `0` (decision D-1c); equality filters refused (approximate type; range/order allowed); aggregate `min/max/avg` allowed, `sum` allowed with documented binary64 rounding
  (`확인 필요` whether to allow sum at all in slice 1: recommend refuse, like Int64).
- **Not Decimal:** `Float` is never a money type; syntax card says so.
- **List/Record stored:** defer to DATA-01b (recommended jsonb + CHECK with bounded length/shape). The measured evidence says these need "parser/facts → migration/profile → write/read/query → SDK/catalog
  → validation" as one coherent package; do scalars first because they are 100% composed of pieces that already exist.
- MySQL: refuse Int64/Float fields at preflight in slice 1 (live MySQL is NOT_RUN on this host; `BIGINT`/`DOUBLE` are natural for a later parity package).

### 4.4 Work packages
| WP | Scope | Files / hot files | Public contract | Risk | Proof |
|---|---|---|---|---|---|
| T1 definition | field-position `Int64`/`Float` with the user-first rule, `field_tt` mirror, range, `default` literal, diagnostics, five forms, syntax card | `sema.rs` (393, 459; **hot**), `parser.rs`, `hmap.rs`, `syntax_card.rs`, `codes.rs`, `ast.rs`; new `crates/aip-cli/tests/stored_scalar_forms.rs` | **Yes** (syntax, facts type string in fields, canonical public catalog) | Medium | compat gate **unchanged** (`canonical_golden`, `language_compat_golden`, `legacy_fingerprint_golden`) + a collision fixture (`enum Int64 { A B }` keeps its old digest) + forms parity |
| T2 PG storage and value path | DDL + CHECKs, migration add-column/backfill, write literal binding, read projection/filter/order/keyset, adoption of existing `bigint`/`float8`, managed + adopted | `crates/aip-migrate/src/lib.rs` (956-990), `external.rs`, `engine/aip-write/src/lib.rs` (**hot, 4325**), `engine/aip-read/src/{scalar,plan}.rs`, `sqlgen.rs`, `aip-transport/src/lib.rs` hunks only | **Yes** (wire values for stored fields) | High (largest blast radius: write + read + migration) | real PG: 2^63-1, -2^63, 2^53+1 round trip; TS over 2^53 exact; Float -0/1e308/NaN/Inf refused (HTTP and direct SQL CHECK); adopted external column of each type; filter/order/keyset oracle vs SQL; migration of an existing table adding the column; rollback; hidden-row negative control for aggregates |
| T3 SDK / catalog | generated TS (`string` for Int64, `number` for Float) and Python (`int`/`float`) field types, public catalog, request validation | `aip-codegen/src/{canonical,lib,python}.rs`, `product/sdk/transport/typed.ts`, `product/python/aip_sdk/__init__.py` (**hot, shared**) | **Yes** (generated types) | Medium | installed SDK TS + Python roundtrip on both wires; negative typecheck (assigning number to Int64 fails); L2 vectors reused |
| T4 MySQL | explicit refusal + compile-only, preflight code | `mysql_write.rs`, `mysql_catalog.rs`, `preflight.rs` | No beyond T1 | Low | preflight refusal test; live MySQL NOT_RUN |

Order: T1 → T2 → T3; T4 anytime after T1. One track can own T1+T2+T4 (they share the type), a second owns T3 after T2's wire is fixed.

---

## 5. HTTP-04 (P0) inbound webhook response model

Acceptance: "기존 async 유지, 필요한 sync 응답·실패·중복 정책 선택" / proof "실제 HTTP 및 durable 경계". Capability standard: webhook = "비동기/제한된 동기 응답 및 서명·중복 정책".

### 5.1 What exists
- Service config `webhooks[]` → `crates/aip-service/src/triggers.rs:230` `WebhookConfig {name, path, operation, principal, tenant, secret_env, previous_secret_envs, signature, max_body_bytes}`;
  engine `engine/aip-transport/src/triggers.rs:77` `Webhook`. Handler `engine/aip-transport/src/lib.rs` `serve_webhook` (~1530-1640), dispatch at ~2211.
- Behavior (all fixed): POST only (`405` otherwise), signature over the exact bytes (`hmac-sha256`, `stripe`, `standard-webhooks`), delivery key from the *signed* value, job input is `{"body": <utf8 text>}`
  (~1585), `submit_service` (~1594), answer is **always** `202 {"ok":true,"id","state"}` (~1600); errors map to 400/401/403/408/409/413/422/429/503 with provider-retry semantics.
  Docs: `product/OPERATIONS.md:114` ("응답은 처리 결과가 아니라 접수 영수증이다 … 응답을 handler가 정할 수 없다"), `:749`, `product/MANAGED-EXECUTION.md:537-566`,
  `product/GETTING-STARTED.md:26` ("webhook에 업무 규격의 동기 응답 → AIP 앞의 게이트웨이(제품 기능이 아님)"), `product/REST.md:16` ("bounded sync webhook remain product work").
- `server::REQUEST_TIMEOUT` is 5 s (`engine/aip-transport/src/server.rs:15`); `serve_webhook` works against `deadline` (a request deadline). `확인 필요` that this `deadline` cannot exceed that.
- Reusable tests: `spikes/spike-v6-transport/tests/{webhook_lifecycle,webhook_rotation,triggers,webhook_oversize}.rs`, MySQL `crates/aip-cli/tests/mysql_webhooks.rs`.

### 5.2 Gap (real providers)
1. **Fixed 202 and JSON body.** Providers that require a specific status/body/content type (`200` + empty, `204`, Twilio-style XML, plain-text `OK`) are not served.
2. **Handshakes.** Meta/WhatsApp-style `GET ?hub.mode=subscribe&hub.verify_token=…&hub.challenge=…` (echo the challenge) and Slack-style POST `{"type":"url_verification","challenge":…}` (echo)
   are refused (`405` for GET; the POST would enqueue a job and answer 202). The provider can never finish setup without a gateway.
3. **Bounded synchronous result** (`"필요한 sync 응답"`): a provider or caller that needs the business answer in the response (payment-intent "client_secret", lookup result, command reply) cannot
   get it; it must poll `jobs/result`.
4. Input is one opaque text field; typed JSON→input mapping is HTTP-02's area (Dot NATIVE-REST is BLOCKED_DECISION) — **out of scope here**, see overlap note.

### 5.3 Recommended design (service config only: no definition, facts, or fingerprint change)
Add an optional `respond` object per webhook. Omitted = today's bytes and behavior (DEFAULT-01 law; one row per key in `interpretation.rs`).

```json
{ "name":"slack", "path":"/hooks/slack", "operation":"receive", "principal":"svc-webhooks", "secret_env":"SLACK_SECRET", "signature":{…},
  "respond": {
    "ack":       { "status": 200, "content_type": "text/plain", "body": "ok" },
    "challenge": { "json_echo": { "match": { "type": "url_verification" }, "field": "challenge" } },
    "result":    { "wait_ms": 3000 }
  } }
```
(not compiler-checked.) Three independent pieces:
- **`ack`**: static status in {200, 201, 202, 204}, static `content_type`, static `body` (≤ 1 KiB). Only changes the success line; error mapping unchanged. Default remains `202` + the JSON receipt.
- **`challenge`**: verified-handshake answers that never enqueue. Two kinds: `query_echo` (GET, verify-token compared constant-time with a secret from env, echo one query value) and
  `json_echo` (POST, signature verified first, body JSON matches a fixed literal pair, echo one field). Both count a new metric outcome `handshake` and never create a job.
- **`result`**: after accepting the job (same signed delivery key), wait up to `wait_ms` (≤ the request deadline, at most 4000 in the first slice) for the job to reach a terminal state; on
  `SUCCEEDED` answer `200` with the operation's declared `output` JSON (validated against the contract exactly as `jobs/result` does); on a declared refusal (`WIRE.RULE_REFUSED`) `422`;
  on any other terminal failure the existing mapping; **on timeout fall back to the normal `202` receipt** (the job keeps running; nothing is cancelled or re-run). A redelivery of the same
  key returns the stored terminal result immediately (idempotent sync answer). Waiting is an *observation* of the same durable job, so exactly-once and UNKNOWN semantics are unchanged.
  A per-webhook semaphore (`max_waiters`, default 16) bounds held connections; over the cap the handler answers 202 immediately. PG: poll the run row with short backoff or reuse the existing job
  wake notification (`확인 필요` which one is cheaper to wire in `serve_webhook`); MySQL: explicit refusal of `result` at startup (relational_jobs path), `ack`/`challenge` are adapter-neutral.
- Secret handling: `challenge.query_echo.verify_token_env` goes through the same secret provider as `secret_env` (SEC-10), and startup fails on an unresolved name like `previous_secret_envs`.
- Preflight/effective-config: new keys in `interpretation.rs`, `aip service check` shows the effective response model, `preflight.rs:265` trigger section validates.

### 5.4 Work packages
| WP | Scope | Files / hot files | Public contract | Risk | Proof |
|---|---|---|---|---|---|
| H1 ack + handshake | `respond.ack`, `respond.challenge`, metrics outcome `handshake`, registry rows, docs | `crates/aip-service/src/triggers.rs`, `engine/aip-transport/src/triggers.rs`, `engine/aip-transport/src/lib.rs` (`serve_webhook` only; **hot, 3915 lines**), `effective_config/interpretation.rs`, `preflight.rs`, `product/MANAGED-EXECUTION.md`, `OPERATIONS.md`, `GETTING-STARTED.md:26` wording | **Yes** (new config keys; no DSL) | Low-medium | real `aip service serve` on PG + loopback provider stub: default bytes identical with `respond` omitted (golden), ack 200/204, GET challenge good/bad token, POST echo with bad signature refused before echo (negative), no job row created by a handshake, replay of the same delivery still converges |
| H2 bounded sync result | `respond.result`, waiter cap, fallback to 202, stored-result replay | `serve_webhook`, `engine/aip-transport/src/durable.rs` (result fetch helper reuse), `relational_jobs.rs` (MySQL refusal) | **Yes** | Medium (connection holding; deadline accounting) | real PG: a worker-free job is needed to finish inside the window — use a **workflow whose only step is a `when`-skipped/`wait`-free result** or (after DATA-04 D2) a `do {…}` job; until then Worker-executed result is NOT_RUN on this host. Timeout → 202 and job completes later; redelivery after completion → 200 stored result; over-cap → 202; refusal → 422 |
| H3 MySQL + docs parity | refusal of `result` on MySQL, `ack/challenge` parity, `mysql_webhooks.rs` cells | `crates/aip-service/src/mysql_service.rs`, `mysql_jobs.rs` (CL-OPS touches: coordinate) | No | Low | compile + refusal test; live MySQL NOT_RUN |

Dependency note: H2's best real proof is worker-free only after DATA-04 D2 exists; H1 can go immediately after approval.

---

## 6. INT-01 (P0) common capability/provider: swap the provider, keep the business contract

Acceptance: "비밀 참조·typed input/output·timeout·error·budget 분리" / proof "서로 다른 adapter 및 교체 시 계약 유지". Capability standard: outbound HTTP "named integration, 인증·typed 응답·timeout·retry·budget"; provider "공통 capability, 구현 교체 시 업무 계약 유지"; alert/payment P1. "실제 provider가 없으면 mock과 구분한다."

### 6.1 What exists
- The *transport* half is strong: `crates/aip-service/src/lib.rs:1385-1439` `IntegrationConfig` (url/method/timeout/max bytes, `secret_header_env`/`secret_query_env`, `oauth2`, `user_oauth`, circuit breaker, `rate_limit`,
  `principal_rate_limit`, `retry` (D-8b statuses), `status_lookup`, `stream`, DNS refresh) with the effect journal, UNKNOWN settlement, Idempotency-Key derivation (`product/MANAGED-EXECUTION.md`).
- The *provider-neutral contract* half is a copy-into-the-app module: `product/modules/{notify,payment,convert}` (`product/modules/README.md`: "plain Node and Python files that an application copies into
  its worker directory"; "adapter maps the neutral message to a provider's API; `mailpit` and `generic` are included, other providers need an adapter function"; payment: "a real provider
  needs its own adapter … None is shipped"). Adapters are **functions** (`aip-notify.mjs:54-57` `adapters = {generic, mailpit}`, `:101-105`; `aip-payment.mjs:35,83,132`, with parallel Python).
  Tests: `cargo test -p aip-service --test provider_modules` (synthetic loopback provider; Mailpit optional).
- Other provider axes each have their own config shape: brokers (`product/BROKERS.md`), models (`ModelServiceConfig`), secrets (SEC-10), object storage, OAuth clients.

### 6.2 Gap
Swapping SendGrid for SES (or Stripe for another gateway) means *writing a new adapter function in two languages* and the mapping of provider errors to retry/UNKNOWN classes is hand-coded in each. So the
"replace provider without touching the business contract" acceptance holds only for providers someone has already coded. There is no adapter conformance harness, no data-only way to describe a
provider, and the error/retry taxonomy (which status = rejected vs retryable vs unknown) is not declared in one place.

### 6.3 Recommended design (no DSL, no ABI change; keep inside modules + service config)
- **Declarative adapter profile** (JSON, versioned `aip-provider-profile/1`) that both module implementations interpret: request mapping (method/path suffix/headers/body template from the neutral message with
  a closed set of substitutions; no code, no eval), response mapping (status classes → `accepted | rejected | retryable`, body fields → neutral typed output such as `messageId`, `sessionId`, `url`), error
  taxonomy table that also emits the matching `retry.statuses` for the integration (so D-8b and the module agree), declared idempotency header name if the provider has its own.
  Ship profiles for the neutral shapes already in the modules (`generic`, `mailpit`) converted from functions to data, so behavior is verified unchanged; third providers are data files.
- **Conformance harness**: `node tools` / cargo test runs one contract suite (send ok, provider 4xx reject, provider 5xx/429 retryable with `Retry-After`, lost reply → `EFFECT_UNKNOWN`, duplicate with same key,
  timeout, secret never in logs/journal) against **two differently-shaped local provider stubs** described only by two profiles. Passing with both proves switch equivalence honestly; the ledger row says
  "mock, not real provider" (standard requires that separation). Real SendGrid/Twilio/Stripe sandboxes stay NOT_RUN with the exact missing account.
- **Secret references** stay `secret_header_env`/`secret_query_env`/secret provider; the profile can name *which* integration field holds the secret but never contains a value.
- Option B (not recommended now): first-class `capabilities:{notify:{provider,…}}` service config and `ctx.capability.call("notify.send", typed)` in the stable ABI. It is the cleaner end state but changes
  the extension ABI (EXT-01) and public config; do it only if profiles prove insufficient.

### 6.4 Work packages
| WP | Scope | Files / hot files | Public contract | Risk | Proof |
|---|---|---|---|---|---|
| I1 profile format + interpreter | JSON schema `spec/provider-profile.schema.json`, Node + Python interpreter inside the modules, `generic`/`mailpit` re-expressed as profiles | `product/modules/notify/*`, `product/modules/payment/*`, new `product/modules/profiles/`, module tests (`product/modules/tests/*`). **No hot engine files** | Yes (new documented file format; no wire/ABI) | Low-medium | `node --test product/modules/tests/modules.test.mjs`, `python3 -m unittest product/modules/tests/test_modules.py`; old function adapters and new profiles produce byte-identical provider requests |
| I2 conformance harness + two stubs | contract suite, two stub providers with different shapes, classification→`retry.statuses` emission | `crates/aip-service/tests/provider_modules.rs` (+ new fixture dir under `crates/aip-service/tests/fixtures/provider-modules/`) | No | Medium: real Workers are needed to run `ctx.http.call` jobs — **NOT_RUN on this host**; the module-level recording-ctx tests and the loopback stubs run anywhere; the real-Worker row waits for a supported host | recording-ctx matrix real; real PG + Worker scenarios NOT_RUN (explicit) |
| I3 operator check | `aip service integrations check <name> --profile p.json` (dry-run against the configured endpoint with a synthetic message, `allow_loopback` rules apply) | `crates/aip-service/src/lib.rs` (CLI section; **hot 6617 lines**, hunk only) | Yes (CLI) | Low | CLI test against a stub |

I1 first; I2 in parallel once the schema is fixed; I3 optional.

---

## 7. FLOW-03 (P1) approval patterns: quorum, reject, deadline, reassignment (and the FLOW-04 problem)

Acceptance: "quorum·반려·기한·재할당을 재사용 가능한 조합으로 표현" / proof "담당 변경·동시 승인·재시작". Capability standard: 승인 — "승인·반려·quorum·기한·담당 변경의 재사용" (P1).

### 7.1 What exists
- `wait signalName timeout 2 days` step: `syntax_card.rs:370-380`, `crates/aip-execution/src/workflow.rs` `Kind::Wait` (~92) and plan parse (~190-199: no `each` on a wait, unique signal per
  workflow, `timeoutMs` within expire). One signal satisfies the step. Table `aip_workflow_signals` has `PRIMARY KEY(run_id, step)` (`workflow.rs:58-61`): **one row per wait**, first writer wins
  (`record_signal` ~1148-1196: later signal → `AlreadySignalled`, `WIRE.CONFLICT`). Signer authorization = the step's `allow`, evaluated at signal time with the caller as `actor` and workflow `input.*`
  + `payload` fields (`product/MANAGED-EXECUTION.md:760-771`) — so "who may approve" is already data-driven, and **reassignment of the approver is a data change** (no new feature needed).
- Timeout fails the step (`WIRE.DEADLINE_EXCEEDED`); workflow `failure collect` lets independent branches finish but a failed/skipped step's output is unreadable (`DEF.UNSUPPORTED`, `syntax_card.rs:348`).
- `when` (CL-WP6), `each` fan-out (≤ 64), `result { out: source }` reading wait outputs, saga `compensate`.

### 7.2 Gap
- "2 of 3 approvers" cannot be written: three independent waits each need their own signal and the join needs all three; no count/"any-of"; booleans cannot be summed in `when`.
- "Any rejection stops the workflow" needs the payload to be read by a `when` on every later step (works only for a single wait).
- "Escalate after 2 days" — a timeout is a failure, not a value; no way to branch on it.
- In-flight runs die on redeploy (see 7.5), which makes a multi-day approval fragile in practice.

### 7.3 Recommended design (needs founder approval: new syntax + one additive table)
```aip
# not compiler-checked
step approve {
  after draft
  wait approval quorum 2 timeout 2 days on timeout continue
  payload { approved: Bool; note: Text(0..200) }
  allow actor in approversOf(input.department)       # evaluated at signal time against current rows
}
step publish { after approve; when approve.approved = true; operation publishDoc; with { doc: input.doc } }
```
- `quorum N` (1 ≤ N ≤ 64, default 1 = today's behavior; the existing syntax is the N=1 case and keeps its facts/digest). Each **distinct signer actor** counts once; a second signal from the same actor
  is a replay (same key/payload) or `WIRE.CONFLICT`. A vote with `approved: false` (the first Bool payload field named `approved`; decision D-6b) is a **rejection** and ends the step immediately
  with output `approved=false` (recommended: reject short-circuit), unless `quorum … tolerate K` is written (out of scope for slice 1).
- **Output** of a quorum wait: `{ approved: Bool, approvals: Int, rejections: Int, timedOut: Bool }` (+ the last payload's other fields). All are Int/Bool/Text so `when`/`with`/`result` can read them
  (they are not "skippable" outputs). This also fixes "count of approvals" without arithmetic.
- **`on timeout continue`**: the step succeeds with `timedOut=true, approved=false` instead of failing, so a later step can `when approve.timedOut = true` and escalate (a second `wait` with a different
  `allow`), which is reassignment-by-escalation without new machinery. Default stays fail (`WIRE.DEADLINE_EXCEEDED`).
- **Reassignment** needs no syntax: `allow` evaluates against current rows on every signal; the proof shows changing the approver row mid-wait moves who may sign (and revokes the old one).
- **Storage:** new additive table `aip_workflow_votes(run_id, step, signer_actor, key, payload_digest, payload, created_at, PRIMARY KEY(run_id, step, signer_actor))` created only when a
  definition uses `quorum` (provisioning path: follow CL-SAGA-P1's additive compensation store and its migrate guard; `확인 필요` exact guard mechanism in `crates/aip-migrate` and whether the infra
  schema digest covers DDL). `aip_workflow_signals` (PK `(run_id, step)`) is unchanged and keeps serving N=1 waits. Completion decision is made under the existing workflow-row lock in
  `record_signal`, so concurrent approvals serialize (same lock the sweeper and signal already share).
- Compatibility: `quorum`/`on timeout` keys appear in facts only when written. Five forms: A/E.ts/E.py/H.ts/H.py (new `wait_quorum.rs`, precedent `compensate_step.rs`).
- MySQL: `mysql_workflows.rs` refusal at compile/preflight (PG first); live MySQL NOT_RUN.
- SDK: `client.jobs.signal(...)` unchanged; response gains `{count, needed}` only on quorum waits (additive, `accepted`/`replayed` unchanged).

### 7.4 Work packages
| WP | Scope | Files / hot files | Public contract | Risk | Proof |
|---|---|---|---|---|---|
| F1 definition | `quorum N`, `on timeout continue`, five forms, sema (payload must have Bool `approved` for quorum >1 or reject short-circuit), facts, syntax card, codes | new `engine/aip-definition/src/wait_quorum.rs`; hunks `parser.rs`, `ast.rs`, `hmap.rs`, `sema.rs` (workflow steps ~3500-3650, **hot**), `syntax_card.rs`, `codes.rs`; forms test | **Yes** (syntax + facts) | Medium | spike-v1-fixture, forms parity, compat/golden gate unchanged, syntax card regen |
| F2 runtime | votes table (additive provisioning), `record_signal` quorum path, reject short-circuit, timeout-continue in the sweeper, output shape, signal response fields | `crates/aip-execution/src/workflow.rs` (**hot 1820 lines**), `workflow_plan.rs`, `engine/aip-transport/src/durable.rs` (signal route only), `crates/aip-migrate` (provision), MySQL refusal `crates/aip-service/src/mysql_jobs/workflows.rs` | **Yes** (new table, signal response) | Medium-high (concurrency, provisioning) | **Worker-free real PG + real service**: workflow of waits only with `result` reading wait outputs: 2-of-3 with concurrent approvals (race at the row lock), duplicate signer, reject short-circuit, late signal `AlreadySignalled`, timeout fail vs continue, **kill and restart `aip service serve` mid-wait** then complete, reassignment (row change mid-wait), forged/unauthorized signer `WIRE.NOT_FOUND` |
| F3 docs + composition | `MANAGED-EXECUTION.md` section, FEATURE-CATALOG entry, escalation example, saga interplay (quorum wait then compensate), TS/Python SDK types | docs, SDK types (hunks) | No | Low | docs parity tests, SDK type tests |

### 7.5 FLOW-04 (P1) in-flight workflow and definition change: a decision, not a package yet
Finding: a run is pinned to the `deployment_digest`/`contract_digest` it was accepted under (`crates/aip-execution/src/workflow.rs:48,858,917`, `engine/aip-transport/src/durable.rs:1284,1867,2318`).
After **any** redeploy that changes the digest, a signal answers `WIRE.DEPLOYMENT_CHANGED` (`product/MANAGED-EXECUTION.md:771`), results are refused (`:141`), and queued/retrying jobs end with
`WIRE.IMPLEMENTATION_CHANGED` (`:329,886`). Saga compensation has a narrow escape (`compensation resume --repin`, `:752`). There is no operator path to continue an ordinary in-flight workflow on a new
deployment and no compatibility rule. Whether the coordinator/sweeper of a stranded workflow fails or just idles: `확인 필요` (not traced).
This directly limits FLOW-03: a two-day approval cannot survive a deploy. Proposed staging: (1) first slice, documented "drain before deploy" plus an operator report (`aip service workflows list --stranded`, read-only) and
a `repin` for a run whose workflow plan digest (step graph + referenced operation contracts, a new hash) is unchanged; (2) later, make the pin the plan digest instead of the deployment digest for waits.
Security point the founder should weigh: the pin exists so a run keeps the authorization/contract it started under; any relaxation must compare *authorization-relevant* content, not only step names.
See decision D-7.

---

## 8. Founder questions (한국어, 객관식)

창시자 상시 지침(추천안 자동 선택)에 따라 각 문항의 **추천안**을 표시했다. 새 공개 문법·wire·설정 계약이 걸린 항목만 묻는다.

**D-1 (DATA-01) 저장 Int64/Float 도입 형태**
- A. 기존 예약 이름 `Int64`/`Float`을 필드 위치에서도 허용하고, 같은 이름의 사용자 enum/resource가 있으면 그쪽이 우선(기존 정의 digest 불변). Int64는 십진 문자열, Float는 유한 binary64 JSON 수. **(추천)**
- B. 다른 철자(예: `BigInt`, `Real`)를 새로 만든다. 충돌은 없지만 같은 의도에 이름이 둘이 된다(PRINCIPLES 관문 6).
- C. 정의 버전 선택자(`syntax 2`)로만 켠다. 가장 안전하지만 작성 비용이 크다.
- 하위: (c) `-0`은 `0`으로 정규화(추천) / 보존. (d) Int64·Float `sum` 1차 제외(추천) / 포함.

**D-2 (DATA-01b) List/Record 저장**
- A. 1차에서 제외하고 스칼라 먼저, 이후 jsonb+CHECK로 별도 패키지 **(추천)**
- B. 스칼라와 함께 한 번에.

**D-3 (DATA-04) Worker 없는 서버 소유 내부 쓰기의 형태**
- A. `operation job … { effect db; do { create/update/delete … } }`로 기존 전이 effect 문법을 job 본문으로 재사용, trigger·workflow·saga가 그대로 호출 **(추천)**
- B. `expose create … internal`을 두고 `webhooks[].create: "Resource"`처럼 trigger 설정이 직접 resource를 지정(문법은 작지만 업무 조건·여러 효과를 못 쓴다)
- C. 현행 유지(Worker extension). 표준 요구가 앱 코드로 남는 제품 공백으로 계속 보고된다.

**D-4 (HTTP-04) webhook 동기 응답 범위**
- A. `respond.ack`(상태·본문 고정)와 `respond.challenge`(핸드셰이크)를 먼저, 이어서 `respond.result`(최대 4초 대기, 시간 초과 시 기존 202로 폴백, job은 계속) **(추천)**
- B. A에 더해 webhook별 요청 기한을 최대 30초까지 올린다(`REQUEST_TIMEOUT` 5초가 전역이라 서버 전체 기한 정책을 건드린다)
- C. 게이트웨이 유지(현행 문서 그대로).

**D-5 (INT-01) provider 교체 계약의 위치**
- A. 모듈 + 선언형 adapter profile(JSON). 새 DSL·ABI 없음, 두 개의 서로 다른 로컬 stub으로 교체 동등성을 증명(실제 provider는 NOT_RUN으로 분리 표기) **(추천)**
- B. `ctx.capability.call` 새 ABI와 `capabilities` 서비스 설정(EXT-01 안정 ABI 변경).
- C. 현행 유지(함수형 adapter를 앱이 작성).

**D-6 (FLOW-03) 승인 문법과 의미**
- A. `wait <signal> quorum N timeout D [on timeout continue]`, 서로 다른 signer만 집계, 반려 1건이면 즉시 종료, 출력은 `approved/approvals/rejections/timedOut` **(추천)**
- B. 반려 허용 수 `tolerate K`까지 1차에 포함.
- C. 승인은 기존 `wait` 여러 개 + 앱 코드로 유지.
- 하위: (b) 반려 판정 필드 이름을 `approved`(Bool)로 고정(추천) / 선언으로 지정.

**D-7 (FLOW-04) 진행 중 workflow와 재배포**
- A. 1차: 재배포 전 drain 문서화 + 읽기 전용 stranded 목록 + 계획 digest가 같을 때만 운영자 `repin` **(추천)**, 2차: 대기 step의 pin을 계획 digest로 대체
- B. 처음부터 계획 digest pin으로 전환(보안 검토 범위가 커진다).
- C. 명시적 workflow `version` 선언 문법.
- D. 현행 유지.

---

## 9. Ranking (product impact ÷ risk) and what can start now

| # | Item | Impact | Risk | Needs decision | Can start now without one |
|---|---|---|---|---|---|
| 1 | LANG-02 L1 | Medium (removes 3 hand-copied tables, P0 row) | Low | no | **yes** |
| 2 | LANG-02 L2 | Medium (finds real SDK/server divergences) | Low-medium | no | **yes** |
| 3 | DATA-04 D0 (matrix) | Medium (closes verification gap on a P0) | Low | no | **yes** |
| 4 | DATA-04 D1-D3 | **High** (removes Worker code for webhook/schedule/step writes; unlocks worker-free proof on this host) | Medium-high | D-3 | after D-3 |
| 5 | HTTP-04 H1 | High for real provider setup (handshakes), low effort | Low-medium | D-4 | after D-4 |
| 6 | INT-01 I1-I2 | Medium-high (provider swap by data) | Low-medium | D-5 (recommended A is small) | after D-5 |
| 7 | DATA-01 T1-T4 | **High** (fundamental types) but widest blast radius | High | D-1, D-2 | after D-1/D-2 |
| 8 | FLOW-03 F1-F3 | High for approval workflows (P1) | Medium-high | D-6, D-7 | after D-6; D-7 decides practical use |
| 9 | HTTP-04 H2 | Medium | Medium | D-4 | after D-4 and ideally after DATA-04 D2 |

Suggested first wave (three tracks, low file overlap): L1 (+L2), D0 (+D1 if D-3 lands), I1. Second wave: H1 then H2, D2, T1.

## 10. Coordination / overlap map

- **Dot NATIVE-REST/WORKFLOW (BLOCKED_DECISION)**: owns typed route/body/result/status/header mapping (HTTP-02). HTTP-04 stays inside `webhooks[]` config and does **not** add typed body mapping; if D-4 is approved
  with a typed input mapping later, it must reuse Dot's mapping grammar. Dot's "worker-free durable native workflow scheduled effects" is deferred *start* of a workflow (`FLOW-JOB-deferred-workflow-recovery-WIP`), not a declarative job body; DATA-04
  `do` does not overlap it but D2 touches the same lease path in `durable.rs`.
- **Dot EXT-01 local Worker author types** (`PRODUCT-local-worker-author-contract-WIP`): LANG-02 excludes Worker authoring types.
- **CL-OPS (IN_PROGRESS: failureClass, bulk redrive, MySQL redrive guard/outbox parity, erase e2e)**: owns `aip-service` jobs CLI, `mysql_jobs`, privacy tests. DATA-04 D2, HTTP-04 H3, FLOW-03 F2 touch `mysql_jobs.rs` /
  `mysql_jobs/workflows.rs` only for explicit refusals: rebase on CL-OPS first, keep hunks minimal.
- **CL-SDK-AUTH2** (`transport/accounts.ts`, `_accounts.py`) and Dot SDK rows share `transport.ts` / `__init__.py`: L1 edits four lines.
- Hot files across packages (serialize owners): `sema.rs` (D1, T1, F1), `engine/aip-transport/src/lib.rs` (H1/H2), `durable.rs` (D2, F2, L1), `workflow.rs` (F2), `aip-write/src/lib.rs` (T2),
  `aip-service/src/lib.rs` (I3). D1, T1 and F1 all touch `sema.rs`: stagger them (recommended order T1 → D1 → F1, each rebased on the previous) or give one track the definition layer for all three.
- Checklist rows touched if accepted: LANG-02, DATA-04, DATA-01 (+SDK-01, LANG-01 five forms), HTTP-04 (+HTTP-02 by reference), INT-01 (+INT-02/INT-03 by reference), FLOW-03 (+FLOW-01/04, BIZ-04).

## 11. Unverified (`확인 필요`)

- Exact MySQL equivalent of `durable.rs:223` `retryable()` and whether a generated constant can replace it there.
- Exact file of the existing real-PG SDK "write unsettled" tests to cite for L1.
- Whether each new Rust file needs a formal-source-profile delta (`tools/formal-source-profiles/*.json`) and what the profile check command is.
- `serve_webhook`'s `deadline` upper bound (5 s `REQUEST_TIMEOUT` is the value found; not traced through `server.rs` to the webhook branch).
- Whether PG job wake notification can be awaited from `serve_webhook` (H2) or polling is simpler.
- Infra schema provisioning for a new additive table (F2): which migrate guard, and whether the infra schema digest covers DDL (CL-SAGA-P1 is the precedent, not read in detail).
- Whether the workflow coordinator of a stranded in-flight run fails it or idles after a redeploy (7.5).
- That `Int64(lo..hi)` ranges and `default` literals for `Int64`/`Float` fit the current parser type-ref shape without a parser change (`parser.rs` type-ref path not read).
- Whether `aip-sema`/`aip-ir` (PoC) reference stored-type names in a way that a collision test would need (not touched by design).
- Every `.aip`/JSON example above is unchecked by the compiler.
