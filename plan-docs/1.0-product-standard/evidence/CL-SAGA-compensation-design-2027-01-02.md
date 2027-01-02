# FLOW-02 saga compensation: build-ready design (read-only audit, 2027-01-02)

Scope: founder decisions D-5 (per-step `compensate <op> with {…}`, reverse order, one at a time, ordinary jobs, stop at UNKNOWN until an operator settles, then resume by operator command)
and D-6 (new compensation table only where declared, existing step-state CHECK untouched, workflow result codes unchanged, status gains `compensation`, user cancel also compensates).
Compatibility rule: facts keys only when used, identical digests otherwise. Standing instruction: choices that remained are picked (section 13) and recorded, none are asked.

Read: `docs/PRINCIPLES.md`, `docs/DECISIONS.md` (OI-X1 still "Open" on `ab294f49`), `NEXT-AREAS-founder-decisions-2027-01-02.md` (D-5/D-6, section 3 FLOW-02), `ACTIVE-PACKAGES.md`,
`engine/aip-definition/src/{branch_step,ast,parser,hmap,codes,sema,syntax_card,jobs}.rs` + commit `a3dca48f` (how step `when` was added), `crates/aip-execution/src/{workflow,workflow_when,jobs,effect_settlement,application_schema,operator_audit}.rs`,
`engine/aip-transport/src/durable.rs` + `durable/workflows.rs` + `durable/workflows_when_tests.rs`, `crates/aip-service/src/{lib.rs (Jobs/Effects/job_effects), mysql_jobs/workflows.rs}`, `crates/aip-migrate/src/{lib.rs (new-table diff), mysql_workflows.rs, mysql_driver.rs}`,
`engine/aip-codegen/src/{public_catalog,canonical}.rs`, `product/sdk/transport/jobs.ts`, `product/python/aip_sdk/__init__.py`. Nothing was built or run; no repo file was edited. Line numbers drift (Dot pushes every few minutes): function names are given.
Every `.aip`/JSON/SQL below is not compiler-checked. `확인 필요` marks an unverified claim.

## 0. Facts that shape the design (verified in code unless marked)

1. **A workflow parent is a never-claimed `aip_jobs` row** (`lease_owner='aip-workflow'`) plus `aip_workflows` + `aip_workflow_steps`. `advance` (PG `durable/workflows.rs`, MySQL `mysql_jobs/workflows.rs`) settles children, calls pure `wf::plan`/`stop_plan`, and ends the run through `store.finish` (`workflow.rs` `Store::finish`) only when **no child is `DISPATCHED`** (`stop_plan`: `!insts.any(Dispatched)`; `plan`: `nothing_pending && all_terminal`). That single point is where every failure, collect-failure, cancel, expiry and revoke converge (`Finish::Failed(code)` / `Finish::Cancelled`). Compensation hangs off it; `plan`, `stop_plan`, `classify`, `failure_code` are not edited, so the existing failure contract keeps its behavior.
2. `snapshot` orders rows `ORDER BY step,idx` (alphabetical), not by declaration: anything order-sensitive must sort by the spec's declaration index.
3. Step rows only move forward (`set_state ... WHERE state IN ('PENDING','DISPATCHED','WAITING')`): a terminal `UNKNOWN` step row is never rewritten, even after the operator settles and `jobs retry`s the child.
4. A child whose effect outcome is unobserved is `FAILED`/`CANCELLED` with an unresolved `aip_effects` row -> `settle_child` maps it to step `UNKNOWN` (`WIRE.EFFECT_UNKNOWN`), which wins `failure_code`. Operator settlement (`effect_settlement::settle`) works only on `FAILED` jobs, appends to `{infra}.aip_effect_settlements` (`APPLIED|NOT_APPLIED`, append-only trigger), and rewrites the journal row (applied -> replayable receipt, not-applied -> `retryableHttp` marker). Afterwards `jobs retry --id <child>` (`Store::redrive`) requeues the **same** run. `redrive` refuses workflow parents (`implementation_digest<>'workflow'`), expired payloads and other deployments.
5. `redrive` sets `result_expires_at=NULL` while a run is queued: a NULL expiry is already an accepted "payload retained" state. `Store::expire_payloads` (jobs) and `workflow::Store::expire_payloads` only touch rows with `result_expires_at<=now`; a finished parent's `grant_data` and `input` are wiped `result_ttl_ms` (1 day, `durable.rs` start) after finish. **Compensation needs the parent's grant and its step outputs after the parent is terminal, so this retention is the one hard coupling** (section 5.3).
6. Rows of `aip_jobs` are never deleted (only payloads are cleared); `aip_workflow_steps`/`aip_workflows` are `ON DELETE CASCADE` children of each other only.
7. PG table creation: `application_schema::ddl(namespace, Features{jobs,messages,workflows})` (fed by `spike_v1_fixture::jobs::declares_*_storage(facts)` in `engine/aip-read/src/sqlgen.rs::create_ddl_in`), the `APPLICATION_TABLES` registry (`is_managed_table`) and `aip-migrate` (`lib.rs`: a managed `CREATE TABLE` missing in the old schema becomes a `SecurityReview` additive step). A new feature flag + registry row is therefore the whole "only deployments that declare it" mechanism on PG. MySQL creates its workflow tables unconditionally in the meta schema (`mysql_workflows::workflow_store_ddl`, `additive_ddl`).
8. The public contract fingerprint excludes the step graph (`canonical.rs`: "The step graph is not [contract]"); the deployment digest (`spike_v1_fixture::digest(facts)`) includes it. So `compensate` changes the deployment digest of the definition that uses it and nothing else.
9. The host enqueue path falls back to an **ordinary job** when `Spec::from_facts` returns `None` (`durable.rs` `workflows::spec_of(...)` then `Store::enqueue`; same in `mysql_jobs.rs:1056`). Therefore "make `from_facts` refuse" is not a safe gate; the compiler must be the last thing enabled (section 11).
10. No per-step workflow state is exposed on the public wire today: `/jobs/status` returns `{"ok":true,"run":run}` (`Run` has no steps). `workflow::Store::steps` is owner-scoped operator/test only. The `compensation` status section is therefore new wire surface, additive.
11. Worker-free proof pattern exists and is the model for this work: `engine/aip-transport/src/durable/workflows_when_tests.rs` drives the exact private `advance`/`signal` against real PG and plays the Worker with `Store::claim`/`Store::finish`; `crates/aip-execution/tests/workflow_store.rs` does store-level tests; `crates/aip-service/tests/jobs_cli.rs`/`job_effects_cli.rs` drive the CLI as a library.

## 1. PRINCIPLES gate (`docs/PRINCIPLES.md` section 4)

1. Realizes principle 1 (no app-written undo/second workflow) and 2/4 (server decides authority and keeps UNKNOWN). Tension: principle 7 (means are not ends) and 4 (no unjustified selections): every place the design could add an option (continue-after-failure, parallel compensation, per-item compensation, operator-authority override) is left out on purpose.
2. Caller expressiveness: unchanged for callers (they send nothing new); for authors it widens: a declared undo instead of hand-written undo.
3. App-authored code shrinks: `compensate refundCard with {…}` replaces an extension-side undo or a second, caller-started workflow.
4. Server authority: the caller never chooses compensation. It runs under the **stored grant of the workflow owner** through the same `child_refusal` gate as a forward child (child `allow`, input contract, `require`, trigger-only refusal, principal guard). A revoked principal stops compensation; there is no operator override (that would be a new authorization model, deferred, section 14).
5. JS/TS/Python: the five authoring forms carry it identically; SDK types are additive.
6. One way to write it: one keyword, no alias root (`this`), no second ordering mode, no `each` variant in the first slice.
7. Means-as-ends: no new IR; facts stay the contract; no service-config key at all (so no interpretation-registry row).
8. Open-list check: OI-X1 is the item being decided by D-5/D-6; P3 edits its `docs/DECISIONS.md` row. Nothing else Open is decided here. Irreversible-last rule from the audit was conditional on D-6 asking for it; D-6 did not, so it is not built.

## 2. Syntax (all five authoring forms)

Shape: one optional key per **job step**. Text: `compensate <operation> [with { field: source; ... }]`. `with` is omitted only when the compensating operation has no inputs.
The step's own `with` keeps its meaning; a `with` written **directly after** `compensate <op>` belongs to the compensation (greedy rule, section 2.4).

### 2.1 A (`.aip`) and E (`.e.ts` / `.e.py`): same text, as for `when`

```aip
operation job placeOrder {
  input { orderId: Int; qty: Int }
  output { chargeId: Text }
  allow actor != null
  effect none
  workflow {
    failure failFast
    step reserve {
      operation reserveStock
      with { orderId: input.orderId; qty: input.qty }
      compensate releaseStock with { orderId: input.orderId; qty: input.qty }
    }
    step charge {
      after reserve
      operation chargeCard
      with { orderId: input.orderId }
      compensate refundCard with { chargeId: charge.id; orderId: input.orderId }
    }
    step confirm { after charge; operation confirmOrder; with { orderId: input.orderId } }
    result { chargeId: charge.id }
  }
}
```

- `.e.ts`: `import { aip } from '@aip/define'; export default aip\`<same text>\`;`
- `.e.py`: `from aip.define import aip` + `SPEC = aip("""<same text>""")`
- Both go through the same text parser, so they need no code beyond A (this is how `workflow_when.rs` wraps them: `wrapped(Form::ETs|EPy, …)`).

### 2.2 H (`.h.ts` / `.h.py`): host literal, strings in the text form's own spelling

```
"steps": {
  "reserve": {"operation":"reserveStock","with":{"orderId":"input.orderId","qty":"input.qty"},
              "compensate":{"operation":"releaseStock","with":{"orderId":"input.orderId","qty":"input.qty"}}},
  "charge":  {"after":["reserve"],"operation":"chargeCard","with":{"orderId":"input.orderId"},
              "compensate":{"operation":"refundCard","with":{"chargeId":"charge.id","orderId":"input.orderId"}}}
}
```

`compensate` object keys are closed (`operation` required, `with` optional). A misspelt key is `DEF.UNKNOWN_KEY` (same closed-key discipline `when` kept, `keys(so, …)` in `hmap.rs::workflow`), never a silently uncompensated step.

### 2.3 Where each form is touched (mirror of `a3dca48f`, which added `when` in exactly these places)

| File | Change |
| --- | --- |
| `engine/aip-definition/src/ast.rs` | `WorkflowStep.compensate: Option<WorkflowCompensate>`; `pub struct WorkflowCompensate { operation: (String, Span), with: Vec<(String, Binding)>, span: Span }` |
| `parser.rs` `workflow_step` | init `compensate: None`; arm `"compensate" => step.compensate = Some(self.workflow_compensate(sp)?)`; `fn workflow_compensate`: `ident` (operation), then `if self.is_kw("with") { self.next(); with = self.binding_block("workflow step compensate with")? }`. Duplicate key -> existing `once(...)` -> `DEF.DUPLICATE` |
| `hmap.rs` `workflow` | add `"compensate"` to the step key allow-list; read object with `keys(co, &["operation","with"], "compensate")`, `bindings(v, vs, "with")` (same helper as step `with`) |
| `codes.rs` `BLOCK_KEYS` | `("workflow step", &[..., "when", "compensate"])`; the diagnostics key lists and `DEF.PARSE_UNKNOWN_KEY` help derive from it |
| `syntax_card.rs` `NOTES` | one row `("workflow step","compensate","compensate refundCard with { chargeId: charge.id }", "<Korean text, section 2.4>")`; regenerate `spec/definition-syntax.md` (`AIP_UPDATE_GOLDEN=1 cargo test -p spike-v1-fixture --test diagnostics`; guarded by `crates/aip-cli/tests/reference_docs.rs`) |
| `sema.rs` | `#[path="compensate_step.rs"] mod compensate_step;` + one hook in `workflow_facts` (section 3); this is a Dot hot file, hunk is ~8 lines |
| `engine/aip-definition/src/jobs.rs` | `declares_compensation_storage(facts)` (any `operations.*.workflow.steps[*].compensate` non-null) |
| `engine/aip-codegen/src/public_catalog.rs` | one `mark("operation.workflow.compensate", name)` where `fan-out`/`wait` are marked, and one `FEATURES` row with `adapters: PG` (section 10) |
| no SDK typing | there is none for the H literal (`define({...})` is untyped), so H needs only `hmap.rs` |

### 2.4 The one grammar subtlety (recorded, not asked)

`newline` is whitespace in the lexer, so `compensate undo` followed on the next line by the step's own `with { ... }` parses that `with` as the compensation's. Rule: `compensate` takes a directly following `with`; a zero-input compensation that must be followed by the step's `with` ends with `;` (`semis()` is not consumed by the check), and the style rule in the card/docs is "write `compensate` as the **last** key of the step".
The failure is loud, never silent: the misparsed `with` is checked against the compensating operation's inputs (`DEF.UNKNOWN_SYMBOL`), and the diagnostic carries `.with_help("`compensate <op>` 바로 뒤의 `with`는 보상의 입력이다. 단계 자신의 `with`는 `compensate`보다 앞에 쓴다")`.
Card text (Korean, as the other rows): "job step이 성공한 뒤 workflow가 실패하거나 취소되면 이 보상 job을 실행한다. 보상은 성공한 step마다 선언 역순으로 하나씩 실행되는 일반 job이다(재시도·멱등·effect journal 그대로). 읽을 수 있는 값은 workflow `input.<필드>`, `after`로 이어진 앞선 step의 출력, 이 step 자신의 출력이다. `when`이 있는 앞선 step의 출력은 읽을 수 없다(`DEF.UNSUPPORTED`). `each`·`wait` step에는 쓸 수 없다. 결과를 모르는(UNKNOWN) step을 만나면 멈추고 운영자가 정산한 뒤 `aip service jobs compensation resume`으로 잇는다."

## 3. Semantic rules and diagnostics (reuse existing codes; no new `DEF.*`)

New file `engine/aip-definition/src/compensate_step.rs` (child module of `sema` like `branch_step.rs`), hook in `workflow_facts` **after** the `match (&step.operation, &step.wait)` block (so the step's own `outputs` are known):

```rust
// own step is temporarily visible to its own compensation only
infos.insert(step.name.clone(), WorkflowStepTypes { outputs: outputs.clone(), fan, conditional: false });
let mut visible_with_self = visible.clone(); visible_with_self.insert(step.name.clone());
if let Some(c) = self.step_compensate(step, &input_types, &visible_with_self, &infos, fan.is_some()) { step_json["compensate"] = c; }
infos.remove(&step.name);   // the normal insert follows
```

(`WorkflowStepTypes` is not `Clone`, hence insert/remove.) `conditional:false` for the own entry is deliberate: a compensation only ever runs for a step that **succeeded**, so its own output exists even when the step carries a `when`. Ancestors keep their real `conditional` flag, so the existing `refuse_bypassable_read` refuses reads of any ancestor that may have been bypassed.

| # | Rule | Code | Notes |
| --- | --- | --- | --- |
| C1 | only on `operation` steps; a `wait` step (no effect) is refused | `DEF.UNSUPPORTED` | message states why ("wait step에는 되돌릴 효과가 없음") |
| C2 | not on an `each` step (first slice; per-instance compensation is a recorded follow-up, section 14) | `DEF.UNSUPPORTED` | |
| C3 | compensating operation exists | `DEF.UNKNOWN_SYMBOL` | |
| C4 | it is a `job`, has no `workflow` (so a compensation can never itself declare a compensation), and is not the workflow's own operation | `DEF.UNSUPPORTED` | identical predicate to the forward step (`target.kind == "job" && target.workflow.is_none() && target.name != operation.name`), so nested-workflow/recursive saga is excluded by construction |
| C5 | every `with` field is an input of the compensating operation | `DEF.UNKNOWN_SYMBOL` | |
| C6 | every input of the compensating operation is bound | `DEF.MISSING_ITEM` | `with` may be omitted only when it has no inputs |
| C7 | binding types are compatible (`workflow_compatible`) | `DEF.TYPE_MISMATCH` | |
| C8 | a value source is `input.<f>`, a literal, or `<step>.<f>` of an **ancestor** (transitively through `after`) or of the step itself | `DEF.UNKNOWN_SYMBOL` | later/parallel steps are not visible: a compensation must not depend on something that may not have run |
| C9 | the output of an ancestor that carries `when` is refused | `DEF.UNSUPPORTED` | existing `refuse_bypassable_read`; the bypassed-step rule of BIZ-01 applies unchanged |
| C10 | `compensate` twice on one step | `DEF.DUPLICATE` | from `once()` in the parser |
| C11 | misspelt key in the H form | `DEF.UNKNOWN_KEY` | closed key set |

What the `with` block may read, decided: `input.*`; ancestors' outputs; the step's own output. There is **no `this`/step-input root**: a step's forward input is only literals and `input.*`/ancestor paths (`Source` has no arithmetic), so every value of it can already be written with the visible roots; a second spelling would violate principle 6. Reading `charge.id` in `charge`'s own compensation is the intended way to refund by provider id.
Fan-out reads follow the forward rules (`step.failed`, lists of scalar outputs) because the resolver is the same function (`workflow_binding`). Not added: the audit's "irreversible effects only in the last step" compiler rule (D-6 did not ask; it would also need an `irreversible` marker that no decision defines).
Advisory not built: a compensating operation's `allow` is evaluated at compensation time against the compensation input (an `allow` that depends on state the forward step has changed can refuse the undo). Documented in the card/MANAGED-EXECUTION text, not a compiler error (`확인 필요` whether a cheap lint is wanted later).

### Facts shape

Only on a step that declares it, inside the existing step object (keys of a `serde_json::Map` are ordered by name, so position is irrelevant):

```json
{"name":"charge","after":["reserve"],"operation":"chargeCard","with":{"orderId":{"path":["input","orderId"]}},
 "compensate":{"operation":"refundCard","with":{"chargeId":{"path":["charge","id"]},"orderId":{"path":["input","orderId"]}}}}
```

`with` is `{}` (present, empty) when the compensating operation has no inputs, so the shape has one reading. No workflow-level key. A definition without `compensate` keeps its facts byte for byte, hence its digest (proof: test in P4, and the existing `spikes/spike-v5-sdk/tests/{canonical_golden,language_compat_golden,legacy_fingerprint_golden}` unchanged). The public contract fingerprint does not change even for the definition that uses it (step graph is excluded), but the deployment digest does, which is correct (section 6, pinning).
Forward compatibility: a newer shape inside `compensate` (for example a future native step kind that Dot's NATIVE-WORKFLOW package may define) is refused by `Compensate::from_fact` returning `None`, the same fail-closed discipline as `Cond::from_facts`. Old binaries reading new facts would ignore the key (`from_facts` reads named keys only): that is the same residual risk `when` carries, and the deployed digest check does not stop a newer `aip service migrate` + older `serve`. `확인 필요`: whether `serve` gates on a facts format version; if not, add a one-line "engine knows `compensate`" refusal in P1 (cost: a `steps[*].compensate` scan at start) rather than accept silent non-compensation.

## 4. Storage

### 4.1 PostgreSQL (`crates/aip-execution/src/workflow_compensate.rs::ddl(schema)`)

Created by `application_schema::ddl` only when the new flag is set (`Features.compensation`, from `declares_compensation_storage(facts)`); `APPLICATION_TABLES` gets `COMPENSATIONS_TABLE`; the registry-parity test (`application_schema.rs` test: `names.len() == 6 + messages + workflows*3`) gains `+ compensation`. Statements are `;`-separated and start `CREATE TABLE {schema}.aip_workflow_compensations (`, as that splitter/test need.

```sql
CREATE TABLE {schema}.aip_workflow_compensations (
  run_id uuid NOT NULL REFERENCES {schema}.aip_workflows(run_id) ON DELETE CASCADE,
  step text NOT NULL,
  ord integer NOT NULL CHECK (ord >= 0),          -- declaration index of the step; compensation runs in descending ord
  decl jsonb NOT NULL,                            -- frozen at accept: {"operation":…,"with":{…facts…}}
  state text NOT NULL CHECK (state IN ('ARMED','PENDING','DISPATCHED','SUCCEEDED','FAILED','UNKNOWN','STEP_UNKNOWN','SKIPPED','WAIVED')),
  job_id uuid,                                    -- the compensating child job
  step_job_id uuid,                               -- the forward child (evidence for STEP_UNKNOWN)
  own_output jsonb,                               -- only when an operator-resolved STEP_UNKNOWN step succeeded after jobs retry
  error text,                                     -- child error code, refusal code or skip reason
  hold text,                                      -- why the head is not advancing (WIRE.UNAUTHENTICATED)
  resolved_by text, resolved_at timestamptz, resolution text,   -- operator resume/waive record
  due_at timestamptz,
  updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  PRIMARY KEY (run_id, step));
CREATE UNIQUE INDEX aip_workflow_compensations_one_running ON {schema}.aip_workflow_compensations(run_id) WHERE state='DISPATCHED';
CREATE INDEX aip_workflow_compensations_due ON {schema}.aip_workflow_compensations(due_at, run_id) WHERE due_at IS NOT NULL AND state IN ('PENDING','DISPATCHED');
CREATE INDEX aip_workflow_compensations_job ON {schema}.aip_workflow_compensations(job_id) WHERE job_id IS NOT NULL;
```

- The partial unique index makes "one at a time" a **database invariant**, not only a coordinator habit.
- `aip_workflow_steps` and its `STEP_STATES` CHECK are not touched. No `aip_jobs`/`aip_workflows` column is added.
- Existing deployment that starts declaring `compensate`: the new managed table arrives through the normal `aip-migrate` diff as a `SecurityReview` additive step (`lib.rs` branch `has_jobs && is_managed_table(name) && !old_tables.contains_key(name)`); nothing else changes. A deployment that later removes the declaration keeps the table (managed tables are never dropped there, `확인 필요` for the drop path), so pending compensations stay addressable (section 5.6).
- Missing table while `compensate` is declared: the accept-time arming insert fails, so `/jobs/enqueue` of that workflow fails loudly at the first request with a DB error (`WIRE.DB_UNAVAILABLE` class). There is no existing startup probe for the workflow tables either (`확인 필요`: none found by grep); adding one is out of scope and not needed for correctness.

### 4.2 MySQL (`crates/aip-migrate/src/mysql_workflow_compensation.rs::compensation_store_ddl(meta_schema)`; compile-only here, live NOT_RUN)

Separate function, **not** appended to `workflow_store_ddl`/`additive_ddl` (those are unconditional); it is invoked only for definitions that declare compensation (`확인 필요`: the call site that knows facts in `mysql_adopt.rs`/`mysql_driver.rs`; `create_meta_tables` has no facts, so the call is likely from the adopt/serve path that already sees the definition).

```sql
CREATE TABLE IF NOT EXISTS `{meta}`.`aip_workflow_compensations` (
  run_id CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, step VARCHAR(128) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
  ord INT NOT NULL, decl JSON NOT NULL, state VARCHAR(16) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
  job_id CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NULL, step_job_id CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NULL,
  own_output JSON NULL, error VARCHAR(512) NULL, hold VARCHAR(64) NULL,
  resolved_by VARCHAR(128) NULL, resolved_at DATETIME(6) NULL, resolution VARCHAR(1000) NULL,
  due_at DATETIME(6) NULL, updated_at DATETIME(6) NOT NULL,
  running TINYINT GENERATED ALWAYS AS (CASE WHEN state='DISPATCHED' THEN 1 ELSE NULL END) STORED,
  PRIMARY KEY (run_id, step),
  UNIQUE KEY aip_workflow_compensations_one_running (run_id, running),   -- NULLs never collide: one DISPATCHED per run
  KEY aip_workflow_compensations_due (state, due_at),
  CONSTRAINT aip_workflow_compensations_state CHECK (state IN ('ARMED','PENDING','DISPATCHED','SUCCEEDED','FAILED','UNKNOWN','STEP_UNKNOWN','SKIPPED','WAIVED')),
  CONSTRAINT aip_workflow_compensations_run FOREIGN KEY (run_id) REFERENCES `{meta}`.`aip_workflows` (run_id) ON DELETE CASCADE) ENGINE=InnoDB
```

MariaDB generated-column syntax is `확인 필요`. MySQL behavior for the first release: explicit refusal (section 10), so this DDL is only built/compiled, not shipped to a live deployment, until package P5.

## 5. Runtime design (PG host; MySQL twin follows the same decisions)

### 5.1 Decision: compensation is a post-terminal phase of the run, not a held RUNNING parent

The parent finishes exactly as today (`FAILED`+same code, `CANCELLED`); compensation then runs from the new table. Reasons: (a) "workflow result codes unchanged" and existing clients (`failure_code`, SDK polling) see the same terminal state at the same moment; (b) the parent has a hard expiry (`run_deadline`), and a compensation halted at UNKNOWN can wait days for an operator; (c) `plan`/`stop_plan`/`classify` stay untouched. Cost: a terminal parent with live work behind it, so retention and status need explicit handling (5.3, 8).

### 5.2 Lifecycle

| When | What (all inside the transaction/savepoint that already owns the workflow row lock) |
| --- | --- |
| **accept** (`workflow::Store::start`, only when `spec.has_compensation()`) | after the step rows are inserted: one `ARMED` row per step that declares `compensate`, with `ord` = declaration index and `decl` = the step's `compensate` facts (`INSERT ... ON CONFLICT DO NOTHING`). The idempotent-replay branch of `start` inserts nothing. The run is now self-describing: its compensation does not depend on the definition being loaded later |
| **finish, non-success** (`advance`, right after `store.finish`, using the `insts` of that round; `Finish::Failed` from `Mode::Run`/failFast/collect, `Expire`, `Revoked`, deployment-held `stop_plan`, and `Finish::Cancelled`) | `compensation::begin`: pure `verdicts(rows, insts)` per armed step (5.4); rows become `PENDING` (`due_at=now`), `STEP_UNKNOWN` (+`step_job_id`), or `SKIPPED` (`error` = reason). If at least one row is `PENDING`/`STEP_UNKNOWN`: parent `result_expires_at=NULL` (5.3). Works with `spec = None` (unpinned deployment) because it reads only `decl` and `insts` |
| **finish, success** | `DELETE` the run's `ARMED` rows (only when `spec.has_compensation()`); no residue on the happy path |
| **compensation sweep** (same tick, same lane as `workflows::sweep`) | one run per pass under `FOR UPDATE SKIP LOCKED` on its `aip_workflows` row (5.5) |
| **operator** | `resume`, `waive` (section 7) |

Begin is called only when the run has armed rows; existence of the table is checked once per non-success finish via `to_regclass` (rare path), so a deployment without the table never runs a compensation query on the success path. `Spec::has_compensation()` gates the accept/disarm calls.

### 5.3 Retention (the coupling from section 0.5)

Begin sets the parent `aip_jobs.result_expires_at = NULL` while any row is `PENDING|DISPATCHED|FAILED|UNKNOWN|STEP_UNKNOWN`. Effects: parent `grant_data`/`input` and `aip_workflow_steps.output` are not wiped (their expiry predicates need `<= now`), so compensation can still be authorized under the stored grant and read the outputs it needs. When every row is `SUCCEEDED|SKIPPED|WAIVED` (`finalize`), the sweep restores `result_expires_at = now + result_ttl_ms` (only `WHERE result_expires_at IS NULL AND state IN ('FAILED','CANCELLED')`), after which the normal payload expiry runs. Status reads already tolerate it: `Store::status` returns `error` unconditionally and `output` only while unexpired (a failed parent has none); `RunSummary.result_expires_at` is `Option`; `jobs list` `redrivable` uses `COALESCE(...,false)`. `확인 필요`: effect of a NULL expiry on the retained-row/retained-bytes admission counters in `durable.rs` (`held`, `retained`), and on the MySQL `after("result_ttl_ms")` twin. If the parent's finish pass is delayed more than `result_ttl_ms` after the generic expiry sweep marked it terminal, the grant may already be wiped: the comp head then fails closed `WIRE.RESULT_EXPIRED` (state `FAILED`, operator waives).
The compensating child uses `ttl_ms = MAX_WORKFLOW_MS` (7 days) instead of the forward 1 day, so an operator has a week to `resume` a failed compensation before its payload window closes (`redrive` needs a live window). `확인 필요`: `durable_admission` does not cap `result_ttl_ms`.

### 5.4 Per-step verdict and ordering (pure, in `workflow_compensate.rs`)

Order: **descending `ord` = reverse declaration order**. Because `after` may only name earlier steps, this is a valid reverse topological order: a step is compensated before any of its ancestors. Steps that are unrelated (parallel branches) are ordered deterministically instead of by completion time (completion timestamps can tie or skew, which would make replays nondeterministic). Where the audit said "reverse completion order", dependency-related steps give the same result and only independent siblings differ.

`verdict(step, insts)` (instance 0; `each` steps cannot be armed):

| Forward step state | Row becomes | `error` (reason) |
| --- | --- | --- |
| `SUCCEEDED` | `PENDING` (defensive: host first checks the child for an unresolved effect, `run_has_unsettled_effect`; if any, `STEP_UNKNOWN`. Reachability of that case is `확인 필요`) | |
| `UNKNOWN` | `STEP_UNKNOWN`, `step_job_id` = forward child | |
| `SKIPPED` with the `when_false` marker (`bypassed(inst)`) | `SKIPPED` | `when_false` |
| `FAILED` | `SKIPPED` | `step_failed` |
| `CANCELLED` | `SKIPPED` | `step_cancelled` |
| other `SKIPPED` (ancestor broken, stop) / `PENDING` / `WAITING` | `SKIPPED` | `not_reached` |

A failed step is not compensated: its effects were not applied or were journaled as failed (classic saga: the step is its own local unit). A step `CANCELLED` with an unresolved effect is already `UNKNOWN` (`settle_child`).

### 5.5 The compensation sweep (new `engine/aip-transport/src/durable/workflows/compensation.rs`; zero new hunks in `durable.rs` beyond status)

Called from the end of `workflows::sweep` (declared module `mod compensation;` inside `workflows.rs`), guarded by `compensation_declared(facts) || table_present`, so a definition that removed `compensate` still drains pending compensations. It reuses the tick and the maintenance lane (`MaintenanceLane::Workflow`); no new lane/metric enum.

```
pass():
  tx; SET LOCAL lock_timeout/statement_timeout; advisory_xact_lock_shared(1095323725, hashtext(schema))   -- same as workflows::pass
  run = store.lock_due_run(tx)   -- SELECT … FROM comp c JOIN aip_workflows w JOIN aip_jobs j
                                 --  WHERE c.state IN ('PENDING','DISPATCHED') AND c.due_at<=clock_timestamp() AND w.state<>'ACTIVE'
                                 --  ORDER BY c.due_at,c.run_id FOR UPDATE OF w SKIP LOCKED LIMIT 1
  savepoint; compensate_advance(...); commit/rollback-to like workflows::pass (failed pass -> defer_due(RETRY_AFTER_MS))
compensate_advance():
  rows = comp rows of run, ORDER BY ord DESC, joined to the child job of DISPATCHED rows
  1. settle the DISPATCHED head from its child:  SUCCEEDED -> SUCCEEDED (output ignored, none stored)
        FAILED|CANCELLED with unresolved effect (run_has_unsettled_effect) -> UNKNOWN   (comp child's own effect)
        CANCELLED -> FAILED (error "cancelled")   ;  FAILED -> FAILED (error = child's error, default WIRE.JOB_FAILED) ;  QUEUED|RUNNING|CANCEL_REQUESTED -> keep
  2. plan = compensation_plan(rows)   -- head = first row in ord-desc order not in {SKIPPED,SUCCEEDED,WAIVED}
        head none                      -> Done:      finalize (restore retention), due_at=NULL
        head DISPATCHED                -> Wait:      due_at = now + COMP_POLL_MS (500)
        head FAILED|UNKNOWN|STEP_UNKNOWN -> Halted: due_at = NULL (nothing behind the head moves)
        head PENDING with hold         -> Halted
        head PENDING                   -> Dispatch(step)
  3. Dispatch: guard(principal) ; UNAUTHENTICATED -> head.hold='WIRE.UNAUTHENTICATED', due_at=NULL (Halted; no override)
                                   DB_UNAVAILABLE | DEPLOYMENT_CHANGED (server fence, not the run's pin) -> due_at = now + RETRY_AFTER_MS
        input = eval(decl.with, input = parent input, insts = step rows (+ own_output overlay))    -- refusal -> head FAILED with the code
        child_refusal(tx, rt, facts, wire, decl.operation, input, actor)   -- the SAME function forward children use: NOT_EXPOSED (op missing/not a job/has workflow),
                                                                        -- trigger-only, input contract, `allow`, `require` (WIRE.RULE_REFUSED <NAME>) -> head FAILED with the code
        jobs.enqueue(NewRun{ owner, actor, grant: parent grant, operation: decl.operation, contract/deployment: CURRENT, key: Spec::comp_key(run, step) = "wf:{run}:{step}:c",
                             ttl_ms: 7d, max_attempts: policy(rt, op).max_attempts, trace_id: parent's })
        head -> DISPATCHED, job_id; due_at = now + COMP_POLL_MS
```

Properties:
- **One at a time**: one dispatch per pass, the unique partial index forbids a second `DISPATCHED` row per run, and the run's `aip_workflows` row lock serializes sweeps, operator commands and (P2) begin.
- **Idempotent**: the child key is deterministic and distinct from forward keys (`…:<idx>` is numeric, `…:c` is not); `enqueue` converges on the existing run for a repeated key; enqueue + `DISPATCHED` are in one savepoint transaction, so a crash leaves either both or neither.
- **Redeploy-safe**: dispatch does not compare the run's contract/deployment digest with the current one (forward steps hold when unpinned; a compensation must not stall forever behind an unrelated redeploy). It resolves values from the frozen `decl`, then validates the result against the **current** definition (`child_refusal`): a compensating operation that was removed or changed incompatibly fails the row loudly (`FAILED` + code) and halts, it never runs something unvalidated. `guard`'s `DEPLOYMENT_CHANGED` is the server-vs-migrate fence, not the run's pin.
- **Value evaluation** does not need `Spec`: a small evaluator in `workflow_compensate.rs` over `decl` sources and `Inst`s infers "this referenced step is an `each` step" from `fan_n.is_some()` on instance 0 (set at expansion). A differential unit test asserts it equals `workflow::Ctx::eval` for every source kind on a fixture spec, so the two cannot drift.

### 5.6 Interactions

- **failFast**: unchanged until `finish`. Running siblings get `cancel_jobs`; the workflow finishes only after none is `DISPATCHED`. A sibling that completed `SUCCEEDED` before the cancel took effect is compensated; a `CANCELLED` sibling is skipped; a `CANCELLED`/`FAILED` sibling with an unresolved effect is `UNKNOWN` (`STEP_UNKNOWN`).
- **collect**: finish is `Failed` only when a non-`each` step is broken or a result cannot be produced; then all `SUCCEEDED` compensating steps are compensated, including independent branches that completed. A collect workflow that **succeeds** (an `each` step tolerated its failures) does not compensate.
- **each steps**: cannot declare `compensate` (C2). A compensating step after an `each` step may read its fan-out outputs. Effects of the `each` instances are **not** undone: a recorded product gap (section 14).
- **wait steps**: no effect, not compensable; a wait that expired/cancelled is just a non-succeeded ancestor.
- **`when`**: a bypassed step (`SKIPPED`+`when_false`) is `SKIPPED('when_false')`; reads of a conditional ancestor's output are refused at definition time (C9) and again in `Spec::from_facts`, so no compensation input can depend on an output that may not exist.
- **User cancel**: `Mode::Cancel` -> `Finish::Cancelled` (or `Failed(WIRE.CANCELLATION_UNCONFIRMED)` when a step is `UNKNOWN`) -> `begin` runs for both. The parent reads `CANCELLED` as today; `compensation` shows the undo. **The owner cannot cancel the compensation**: cancelling a terminal parent is a no-op, and a direct `/jobs/cancel` on a compensating child (it is an owner job) turns that row `FAILED('cancelled')`, which halts and needs an operator (`redrive` refuses `CANCELLED`; only `waive` resolves it).
- **Expire / deployment-held stop**: `Failed(deadline_exceeded|WIRE.DEPLOYMENT_CHANGED)` compensates like any failure. **Revoked principal**: `Failed(WIRE.UNAUTHENTICATED)`; rows are created, the first dispatch is refused by `guard`, the head is `PENDING` with `hold='WIRE.UNAUTHENTICATED'` and `due_at=NULL`. Compensation never runs under a revoked grant; `resume` re-checks (a re-enabled principal proceeds), otherwise the operator `waive`s after handling it by hand. An operator-authority override is a new authorization model and is deferred (section 14).
- **Nested jobs**: a compensating operation is an ordinary Worker job and may itself start child jobs/effects; its outcome is decided by its own terminal state and effect journal, exactly like a forward step. Workflow-in-workflow is excluded by C4. `확인 필요`: whether `run_has_unsettled_effect(child)` covers a nested job's effects (the MySQL settle path has a `--prefix` for them); the behavior inherited is the forward one.
- **Crash/restart**: every mutation is in the locked transaction/savepoint; restart re-reads rows. Points: crash after `finish` but before `begin` is impossible (same savepoint); crash between enqueue and `DISPATCHED` impossible (same savepoint, plus the deterministic key); two sweepers on one run: `SKIP LOCKED` on the workflow row; sweeper vs operator: row lock + `lock_timeout` (`WIRE.DB_UNAVAILABLE`-class retry message); replayed sweep: no-op on terminal rows.
- **Runs accepted before `compensate` was added**: no armed rows, no compensation (stated in docs).

### 5.7 State machine of one compensation row

```
ARMED --(finish non-success)--> PENDING | STEP_UNKNOWN | SKIPPED(reason)          ARMED --(finish success)--> (row deleted)
PENDING --dispatch--> DISPATCHED --child SUCCEEDED--> SUCCEEDED
                               --child FAILED/CANCELLED--> FAILED          (halts)
                               --child FAILED/CANCELLED + unresolved effect--> UNKNOWN   (halts)
PENDING --refusal/value error/expired payload at dispatch--> FAILED        (halts)
PENDING --guard UNAUTHENTICATED--> PENDING + hold                           (halts)
STEP_UNKNOWN --resume, evidence: not applied--> SKIPPED('settled_not_applied')
STEP_UNKNOWN --resume, evidence: applied / child succeeded after retry--> PENDING (own_output if known)
FAILED|UNKNOWN --resume (redrive of the SAME compensating child)--> DISPATCHED
FAILED|UNKNOWN|STEP_UNKNOWN|PENDING(hold) --waive (reason required)--> WAIVED
```
`SUCCEEDED|SKIPPED|WAIVED` are terminal. Compensation is `COMPLETED` when all rows are terminal.

## 6. Unknown-outcome guarantees (the invariant list the tests must prove)

1. The runtime never resends and never compensates an unresolved effect. A `STEP_UNKNOWN` head blocks every row behind it (earlier steps in the workflow), so nothing is undone "past" an uncertain step.
2. `STEP_UNKNOWN` resolution is evidence-based, performed only by the operator command and only when the forward child has **no unresolved effect left** (`run_has_unsettled_effect` false, else `WIRE.EFFECT_UNKNOWN`):
   - forward child `SUCCEEDED` (the operator settled then `jobs retry`'d it and it finished): step outcome is "succeeded with output" -> `PENDING` with `own_output` = the child's output (read through `settle_child`-style size/expiry limits);
   - forward child `FAILED|CANCELLED`, **no** `APPLIED` row in `aip_effect_settlements` for that run -> not applied -> `SKIPPED('settled_not_applied')`;
   - forward child `FAILED|CANCELLED` with at least one `APPLIED` settlement (the provider did the work, the job was not completed) -> compensation is needed: `PENDING`; if the declared `with` reads the step's **own** output, which does not exist, the command refuses with "`jobs retry --id <child>` 먼저(출력이 있어야 보상 입력을 만들 수 있음)" instead of guessing.
   - forward child `QUEUED|RUNNING|CANCEL_REQUESTED` (retried, not finished): refuse (`WIRE.JOB_NOT_READY`-class message), try later.
3. A compensating job's own `UNKNOWN` is never retried by the runtime: the operator settles its effect (`effects settle --run <compensating child id>`), then `resume` redrives the same child (same run, same journal, replay instead of resend).
4. No automatic retry of a `FAILED` compensation beyond the job's own `job_policies` attempts (they are ordinary job retries); a terminal failure halts.
5. `resume`/`waive` never call a provider and never create a second child for the same `(run, step)`.

## 7. Operator surface (P3) : `aip service jobs compensation …`

New nested subcommand beside `Jobs::Effects` (`lib.rs` `enum Jobs` + one match arm; logic in new `crates/aip-service/src/compensation_cli.rs`). Authority and wiring copy `job_effects`: migration role via `migrate_database_url`, shared deployment lock, `tokio::time::timeout`, result code `COMPENSATION_UNSETTLED` on an unknown commit, `--operator` required for writes, stored in `resolved_by`; an SEC-11 audit row through `operator_audit::record(..., "$compensation.resume"|"$compensation.waive", …)` with ids only.

| Command | Effect |
| --- | --- |
| `list [--state HALTED\|RUNNING] [--limit N]` | runs that have non-terminal compensation: run id, operation, head step and state, `hold`, `error`, ids of the compensating child and the forward child, age. No input/output/grant payloads (same discipline as `jobs list`) |
| `show --id <run>` | all rows of one run in execution order |
| `resume --id <run> --operator <name> [--reason <text>]` | acts on the head row once, under the run lock: `STEP_UNKNOWN` per section 6.2; `FAILED|UNKNOWN` -> `Store::redrive` of the **same** compensating child (refusal mapping: unresolved effect -> `WIRE.EFFECT_UNKNOWN`, `NotFailed`/`Expired`/`DeploymentChanged` -> a message telling the operator to `waive`); `PENDING`+`hold` -> clear the hold and re-arm `due_at=now`; `DISPATCHED`/none -> "nothing to resume". The sweeper then continues automatically to the next halt, so an operator normally runs `resume` once per halt |
| `waive --id <run> --step <step> --operator <name> --reason <text>` | record that the undo was handled by hand: row -> `WAIVED`, reason mandatory (1000 chars, same validation as settlement), refused for a `DISPATCHED` row. Waiving an `UNKNOWN`/`STEP_UNKNOWN` row does not touch the effect journal (the uncertain effect stays visible in `effects list`) |

Interplay with the existing commands (documented): after `effects settle` on a **forward** child the operator runs `jobs retry --id <forward child>` only if the business wants the step to complete (then `resume` compensates it with its real output), or runs `resume` directly when the settlement was `not-applied`. After `effects settle` on a **compensating** child, `resume` redrives it (the existing `jobs retry` also works on it, `resume` additionally moves the row back to `DISPATCHED`). `effects settle` keeps its own printed hint `next: jobs retry`; P3 adds a second line when the run belongs to a compensation row (`jobs compensation resume --id <workflow run>`). `jobs retry` of a workflow parent stays refused.

## 8. Status and SDK surface (P2 server, P3 SDK)

`/jobs/status` (and the cancel response, which returns the same run) for a **workflow parent whose compensation rows exist** gets an additive `run.compensation`, attached at the JSON level in the existing handler (`durable.rs`, ~5 lines: the `Run` struct is not changed, so no other constructor is touched). It is owner-scoped like the run, omitted while the workflow is `ACTIVE`/`SUCCEEDED` and for runs without rows. The lookup runs only when `workflows::declared(facts)` and the table exists (`to_regclass`), so other deployments/queries are unaffected.

```json
"compensation": {
  "state": "HALTED",                       // RUNNING | HALTED | COMPLETED
  "reason": "UNKNOWN",                     // HALTED only: UNKNOWN | FAILED | HELD
  "code": "WIRE.EFFECT_UNKNOWN",           // HALTED only: WIRE.EFFECT_UNKNOWN | WIRE.COMPENSATION_FAILED | WIRE.UNAUTHENTICATED (hold)
  "steps": [                               // execution order (reverse declaration)
    {"step":"charge","state":"SUCCEEDED","job":"<uuid>"},
    {"step":"reserve","state":"UNKNOWN","unknown":"step","job":null},
    {"step":"audit","state":"SKIPPED","reason":"when_false"}
  ]
}
```

Public per-step states: `PENDING`, `RUNNING` (=`DISPATCHED`), `SUCCEEDED`, `FAILED` (+`error`), `UNKNOWN` (+`unknown`: `"step"` for `STEP_UNKNOWN`, `"compensation"` for `UNKNOWN`), `SKIPPED` (+`reason`), `WAIVED`. Only codes and ids, never payloads. The workflow's `state`/`error` do not change: `WIRE.JOB_FAILED`, `WIRE.EFFECT_UNKNOWN`, `CANCELLED`, `deadline_exceeded` stay exactly as today.
`WIRE.COMPENSATION_FAILED` is reused as the section `code` (no new registry entry): its registry text (`engine/aip-transport/src/wire_codes.rs`, `spec/wire-errors.md`) currently says "A write extension … MongoDB or Redis"; P3 rewords it to cover both ("a compensation could not be completed: a write extension's external undo, or a workflow compensation step that failed"). `확인 필요`: the registry/spec-parity test and `spikes/spike-v6-transport/tests/client_codes.rs:180` (asserts the code is absent from two *other* classes; expected unaffected).
SDK (additive, no generator bytes change): TS `product/sdk/transport/jobs.ts` — `JobCompensation` type, optional `compensation` on `JobReceipt`, strict validator beside `validRejection` (allowed keys/states only, else `CLIENT.PROTOCOL_ERROR`); Python `product/python/aip_sdk/__init__.py` — `JobCompensation` TypedDict, `_valid_compensation` in `_job_run`. Unknown server fields stay tolerated as today, so old SDKs against a new server keep working.

## 9. What stays exactly as it is

`plan`, `stop_plan`, `classify`, `failure_code`, `settle_child`, `Store::finish`, `STEP_STATES` and the `aip_workflow_steps` DDL, `aip_workflows` DDL, the workflow result codes, `jobs retry`/`effects settle` semantics, `job_policies` (comp children use the compensating operation's own policy), all service config (no key added), the public contract fingerprint, and every definition that does not use `compensate` (facts, digest, DDL, sweep SQL). Test F0 of the audit (characterize the existing failure contract) is the regression net and must stay green unchanged in every package.

## 10. Adapters and MySQL

PG only in the first release, by an existing mechanism rather than new code: the `FEATURES` row `operation.workflow.compensate` has `adapters: PG`, so a MySQL deployment that declares it is refused by the catalog gate ("A feature missing an adapter is refused there, never emulated", `public_catalog.rs`). Defensive second line: `mysql_jobs.rs` workflow start (`Spec::from_facts` site) returns `WIRE.NOT_AVAILABLE` when `spec.has_compensation()` (so a mis-gated MySQL deployment can never run a saga silently uncompensated). P5 (optional, compile-only on this host) is the MySQL twin.

## 11. Implementation packages (build in parallel where files are disjoint, integrate strictly in this order)

Order rationale: the compiler is the switch. Until P4 merges, no definition can produce `compensate` facts, so P1–P3 can land on main with hand-patched facts in tests and zero product exposure (and `from_facts` returning `None` would not be a safe gate: section 0.9). P4 is developed in parallel but merged last.

### P1 — Contract core and store (execution crate; no host, no syntax)

Outcome: the facts shape is defined and parsed fail-closed; the table, the pure planner and the PG store exist and are proven on a real PostgreSQL.
Files: new `crates/aip-execution/src/workflow_compensate.rs` (`Compensate`, `Decl`, `verdicts`, `compensation_plan`, evaluator, `ddl`, `Store`: `arm`, `disarm`, `begin`, `lock_due_run`, `rows`, `set_row`, `defer_due`, `finalize`, `resume_head`, `waive`, `status`); small hunks in `workflow.rs` (`StepSpec.compensate`, `from_facts` parse + validation: job step, no `each`, reads only visible ∪ self, conditional ancestors refused, closed keys; `Spec::has_compensation`, `Spec::comp_key`, `Store::start` arm hook) and `lib.rs` (`pub mod workflow_compensate`); `application_schema.rs` (`Features.compensation`, registry row, ddl, parity test); `engine/aip-definition/src/jobs.rs` (`declares_compensation_storage`) + `engine/aip-read/src/sqlgen.rs` (feed the flag; hot file, 1 line); `mysql_jobs.rs` defensive refusal (1 hunk). Constants: `COMP_POLL_MS=500`, `COMP_RETRY_MS=5000`, `COMP_CHILD_TTL_MS=MAX_WORKFLOW_MS`.
Risk: medium-high (shared `Spec`, migration registry). The `Features` struct gets a field: its two non-test constructors are `sqlgen.rs` and tests using `..Default::default()` (`jobs.rs:933`), check with `cargo check`.
Tests: (pure, in-file) every verdict row of 5.4; ordering by `ord`, halting on each of FAILED/UNKNOWN/STEP_UNKNOWN/hold, one DISPATCHED, Done; evaluator-vs-`Ctx::eval` differential over literal/input/step/each-step/failed/succeeded sources; `Spec::from_facts` refusals (compensate on wait/each step, read of a conditional ancestor, unknown key, bad shape, non-object); `declares_compensation_storage`; registry parity (`names.len()`); definitions without the feature produce identical `ddl` statements (string equality with the pre-change output for the 7 flag combinations). Real PG: new `crates/aip-execution/tests/workflow_compensation_store.rs` (pattern `workflow_store.rs`): arm at `start` and replay of `start`, begin (each verdict), partial unique index rejects a second `DISPATCHED`, two connections on `lock_due_run` (one gets it, one skips), retention NULL then restore and `expire_payloads` leaves a NULL-expiry parent's grant/outputs intact, DELETE of armed rows on success, `ON DELETE CASCADE`.
Mark: facts golden `spikes/spike-v6-transport/tests/fixtures/workflow-saga.facts.json` (hand-written) that P4 must reproduce.

### P2 — PostgreSQL host: accept, finish, sweep, status, retention

Outcome: a workflow with armed rows really compensates (worker-free proof), survives restart, and reports `run.compensation`.
Files: `engine/aip-transport/src/durable/workflows.rs` (hot dir; hunks: `mod compensation;`, `compensation_declared`, the `finish` call site in `advance` using the post-`checked_workflow_finish` value: `if !Succeeded { compensation::begin(...) } else if spec.has_compensation() { disarm }`, a call at the end of `sweep`); new `engine/aip-transport/src/durable/workflows/compensation.rs` (pass/advance/status attach; reuses `child_refusal`, `guard`, `run_has_unsettled_effect`, `policy`, `bundle`); `durable.rs` (hot; ~5-line status attach in the `/jobs/status` and cancel branch).
Risk: high (hot files, coordinator ordering, the one place that mutates retention). Touch order from the audit applies (after `aip-transport` auth/bulk hunks).
Tests (in-crate, like `workflows_when_tests.rs`; facts = compiled fixture without compensation, then patched with the P1 golden shape; `aip_migrate::init_with_wire` creates the table because P1's flag sees the patched facts), file `durable/workflows/compensation_tests.rs`, Worker played by `Store::claim`/`finish`/`fail`:
1. failFast failure at the third step: reverse order, exactly one compensating job exists non-terminally at any moment (asserted after every `pass`), keys `wf:<run>:<step>:c`, workflow `state/error` identical to the no-compensation baseline run, `COMPLETED`, retention restored.
2. User cancel with a running child: child cancelled, parent `CANCELLED`, `SUCCEEDED` steps compensated.
3. `when`-bypassed and failed and cancelled steps are `SKIPPED` with their reasons; compensating step reading an ancestor that carries `when` cannot be built (facts refused by P1).
4. Restart (`Fixture::restart`) between begin and first dispatch, and between two dispatches; replayed `pass` x3: one job per step.
5. Two concurrent sweepers on two connections: one dispatch.
6. Compensating child fails (attempts exhausted): head `FAILED`, later rows untouched and still `PENDING`, section `HALTED/FAILED/WIRE.COMPENSATION_FAILED`, workflow code unchanged.
7. Forward child `UNKNOWN` (unresolved `aip_effects` row on a `FAILED` child): head `STEP_UNKNOWN`, rows ordered behind it do not run, rows ahead (later steps) do run first; section `HALTED/UNKNOWN/WIRE.EFFECT_UNKNOWN`.
8. Compensating child `UNKNOWN`: same halt, `unknown:"compensation"`.
9. Revoked principal: rows created, head held `WIRE.UNAUTHENTICATED`, no child job created.
10. Unrelated redeploy (facts changed elsewhere, server fence re-pinned): compensation still runs from `decl`; compensating operation removed -> head `FAILED` `WIRE.NOT_EXPOSED`.
11. Deployment without compensation: no table, `to_regclass` null, sweep and success-path finish issue no compensation SQL (counted via `pg_stat_statements`-free approach: run against a schema where the table does not exist and assert no error), workflow results identical to baseline; and the F0 characterization tests unchanged.
12. `run.compensation` shape for each state, absent while `ACTIVE`/`SUCCEEDED`, owner-scoped (another owner gets nothing).
Not runnable: Worker-executed compensating jobs with real effects (F5), MySQL.

### P3 — Operator commands, SDK, docs, registry text

Outcome: a halted saga can be inspected, resumed and waived; TS/Python clients read `compensation`; OI-X1 is closed in the decision record.
Files: new `crates/aip-service/src/compensation_cli.rs`; `crates/aip-service/src/lib.rs` (hot; `Jobs::Compensation`, dispatch arm beside line ~3326, the `effects settle` hint line); `workflow_compensate.rs` operator functions if not already in P1; `product/sdk/transport/jobs.ts`, `product/python/aip_sdk/__init__.py`; `engine/aip-transport/src/wire_codes.rs` + `spec/wire-errors.md` (reword `WIRE.COMPENSATION_FAILED`); `product/MANAGED-EXECUTION.md` (new subsection next to "실패 정책"), `docs/DECISIONS.md` (OI-X1 -> decided 2027-01-02 with D-5/D-6 link), `plan-docs/1.0-product-standard/ACTIVE-PACKAGES.md` (owner row `CL-WP8 saga`, see section 12), evidence file (new).
Risk: medium (`lib.rs` is hot but the hunk is an enum variant and one arm).
Tests: `crates/aip-service/tests/job_compensation_cli.rs` (library-driven like `jobs_cli.rs`, real PG, no Worker): `list/show` output has no payload; `resume` on `STEP_UNKNOWN` for each evidence case of 6.2 (unresolved -> `WIRE.EFFECT_UNKNOWN`; settled not-applied -> skipped; settled applied without retry and own-output read -> refused with the hint; applied + forward child retried to `SUCCEEDED` -> compensated with its output; child still queued -> refused); `resume` after a failed compensating child redrives the same job (job count unchanged, attempt reset, journal preserved), `CANCELLED`/expired/other deployment -> `waive` guidance; `waive` requires a reason, refuses `DISPATCHED`, records operator + time; `effects settle` on a compensating child then `resume`; an unknown commit path message; audit rows written. SDK: `product/tests/job-compensation-sdk.test.mjs` + a Python case in the existing Python SDK test (strict parse accepts valid shape, rejects unknown state/extra key, old response without the field unchanged).

### P4 — Definition language (all five forms), sema, catalog; merged last, switches the feature on

Files: section 2.3 table and section 3. New: `engine/aip-definition/src/compensate_step.rs`; tests `spikes/spike-v1-fixture/tests/workflow_compensate.rs` (this repo's `when` precedent lives in `spikes/spike-v1-fixture/tests/workflow_when.rs`, not in `crates/aip-cli/tests` as the audit suggested). Hot file `sema.rs` hunk (~8 lines) and `public_catalog.rs`.
Risk: medium (syntax is public contract; parse ambiguity in 2.4; hot sema).
Tests (pattern of `workflow_when.rs`): (a) one contract in all five forms: `wrapped(A|ETs|EPy|HTs|HPy)` produce equal facts and equal digest, and equal to the P1 golden shape; (b) a definition without `compensate` keeps facts and digest (strip the line, compare; also the three `spike-v5-sdk` goldens unchanged); (c) refusal table, one case per C1–C11 including "reads an ancestor that carries `when`", "reads a later step", "reads an own-output field that does not exist", "compensating operation is a workflow", "is itself", "is missing an input", "wait step", "each step"; (d) same refusals via the H literal forms and a misspelt `compensate` key; (e) the `with` ambiguity case yields the helpful diagnostic; (f) card/spec regeneration and `reference_docs.rs`; (g) public catalog marks the feature only when used and lists PG only. End-to-end: the P2 scenarios 1, 7 and 2 re-run with **compiled** facts (no patching), proving compiler->accept->arm->finish->compensate->status with one contract.

### P5 (optional, after P4) — MySQL twin

`crates/aip-migrate/src/mysql_workflow_compensation.rs` (DDL 4.2 + store), `crates/aip-service/src/mysql_jobs/workflow_compensation.rs` (host), hunks in `mysql_jobs/workflows.rs` and `mysql_workflows.rs::start/finish`, flip the catalog row to `PG_MYSQL`. Compile and unit-level only on this host; live MySQL stays NOT_RUN (no server), and the catalog row is flipped only when a live run exists. Until then MySQL refuses (section 10).

## 12. Coordination with Dot and local owners

- **Dot NATIVE-REST/WORKFLOW (BLOCKED_DECISION, worker-free native scheduled effects)**: no native step executor is invented. `decl` is `{"operation":…,"with":…}` for job operations; a native compensation step kind would be an added, closed `decl` shape parsed by `Compensate::from_fact` (unknown shape -> `None` -> row fails closed), so P1–P4 need no rework when Dot decides. The natural future: a native `apply` step as the compensation executor; that removes the Worker dependency from the proof.
- Hot files and minimal hunks: `sema.rs` (P4, 8 lines), `public_catalog.rs` (P4), `sqlgen.rs` (P1, 1 line), `durable/workflows.rs` + `durable.rs` (P2), `aip-service/src/lib.rs` (P3). Suggested touch order per the audit's serial-merge note: `interpretation.rs` rows (none here) -> `aip-auth` -> `aip-transport` (P2) -> `aip-service` (P3) -> `sema.rs` (P4).
- Local owner row to add in `ACTIVE-PACKAGES.md` (owner local Claude): `CL-WP8 saga compensation | FLOW-02 | base <SHA at start> | new workflow_compensate.rs, workflows/compensation.rs, compensation_cli.rs, compensate_step.rs | IN_PROGRESS`. Checklist state of FLOW-02 stays "partial": F5 (controlled real provider compensation and reconciliation with a Worker) is BLOCKED_ENV and must not be replaced by a mock.
- Each package: own PG17 cluster on the assigned port, `CARGO_TARGET_DIR` on `/Volumes/Backup`, `-j 2`, only the affected crates (`aip-definition`, `spike-v1-fixture`, `aip-execution`, `aip-transport` (imported as `spike_v6_transport`, package name `확인 필요`), `aip-service`, `aip-migrate` compile check), no full suite.

## 13. Choices made under the standing instruction (recommended + why)

| # | Choice | Why (principle / evidence) | Rejected alternative |
| --- | --- | --- | --- |
| 1 | Compensation is a phase **after** the parent finishes | result codes unchanged (D-6), parent expiry cannot bound an operator wait, planner untouched | hold the parent `RUNNING` (breaks expiry and client polling) |
| 2 | Order = reverse **declaration** order, deterministic | valid reverse topological order; replay-stable; independent of clock skew | reverse completion time (audit wording; nondeterministic for siblings) |
| 3 | A failed compensation **halts** (operator `resume`/`waive`), later undo does not run | later undo may depend on the failed one; matches "stop at UNKNOWN" spirit; nothing silent | continue past failures (legacy Mongo/Redis saga) |
| 4 | Accept-time armed rows with frozen `decl` | compensation survives redeploys, is never silent, needs no `Spec` at finish | resolve from the current definition (stalls or skips after any redeploy) |
| 5 | Retention via NULL `result_expires_at` while pending | no new `aip_jobs` column, precedent in `redrive`, grant/outputs stay | copy grant into the new table (longer-lived secret copy); add a column (alters an existing table) |
| 6 | `with` may read `input`, ancestors, own output; no `this` root | principle 6; forward input is re-expressible; own output is the provider-id case | step-input alias |
| 7 | Own step may carry `when`; conditional **ancestors** are unreadable | compensation only runs for a step that ran | refuse own reads on conditional steps |
| 8 | `each` and `wait` steps not compensable in the first slice | per-instance rows/keys need their own design; wait has no effect | per-item compensation now |
| 9 | Revoked principal: rows held, no override | override is a new authorization model (AGENTS.md boundary) | operator-authority run |
| 10 | Owner cannot cancel a compensation | it is the safety net of the decision; operator `waive` is the audited exit | user cancel aborts undo |
| 11 | `STEP_UNKNOWN` resolved only from settled evidence, with the own-output refusal | "never guess"; uses the existing settlement ledger | infer from journal SUCCEEDED rows |
| 12 | `waive` command added beside `resume` | without it a permanently failed undo (cancelled child, expired payload, removed operation) has no exit | leave it stuck |
| 13 | Reuse `WIRE.COMPENSATION_FAILED`, reword registry text; no new code | fewest codes; the meaning is the same family | new `WIRE.*` |
| 14 | MySQL refused via existing catalog adapter gate until a live twin exists | "never emulated"; matches filtered-report precedent | ship unverified MySQL |
| 15 | No service-config key, no `job_policies` change | no interpretation-registry row, digests untouched | per-saga policy knobs |
| 16 | Compensation children get a 7-day result window | operator needs `redrive` time | default 1 day |
| 17 | No irreversible-last compiler rule | D-6 did not request it; no marker is defined | build it |

## 14. Recorded gaps / deferred (each needs its own decision or work, none blocks P1-P4)

- Per-instance compensation of `each` steps (instances that succeeded before a failure are not undone: visible product gap).
- Operator-authority compensation for a revoked/erased owner (authorization model).
- Compensation of a workflow accepted before `compensate` was declared (no rows by design).
- An `allow`/`require` on the compensating operation that depends on state the forward step changed can refuse the undo; documented, a lint is optional.
- A `FAILED` compensating child cannot be redriven across a redeploy, after its 7-day window, or after an owner cancel: `waive` is the exit.
- F5 proof with a real provider and a Worker (BLOCKED_ENV).
- Old-binary + new-facts silent ignore (section 3 facts paragraph), pending the `확인 필요` on a facts format gate.

## 15. What can run on this host without a Worker (proof levels)

| Level | Reachable here? | Where |
| --- | --- | --- |
| Pure planner/evaluator/facts parsing | yes | P1 in-file tests |
| Real PG17 store (own cluster, assigned port; `AIP_TEST_DATABASE_URL`, `AIP_TEST_ADMIN_URL` read from the test files' guards) | yes | `crates/aip-execution/tests/workflow_compensation_store.rs` |
| Real PG coordinator (`advance`/sweep/status) with the Worker simulated by `Store::claim`/`finish`/`fail` and UNKNOWN simulated by an unresolved `aip_effects` row on a failed child | yes | P2 `compensation_tests.rs` |
| Operator CLI against a real schema | yes | P3 `job_compensation_cli.rs` (library-driven, no server) |
| Compiler -> real PG end to end without Worker | yes | P4 compiled re-runs |
| Worker-executed compensating job with a real effect / provider reconciliation | **NOT_RUN** (isolated Worker does not start on this host; F5 BLOCKED_ENV) | |
| Live MySQL/MariaDB | **NOT_RUN** (no server/container); MySQL refused by catalog | |
| Browser/SDK against a live server | SDK unit tests only; live-server SDK E2E follows the Worker-free pattern `확인 필요` | |

## 16. Unverified (`확인 필요`) summary

1. Facts format/engine-version gate that stops an older `serve` from ignoring `compensate` (section 3).
2. `durable_admission` caps on `result_ttl_ms` for the 7-day compensating child; effect of NULL `result_expires_at` on the retained-row/bytes counters and the MySQL twin (5.3).
3. Whether a `SUCCEEDED` child can hold an unresolved effect row (defensive check in 5.4) and whether `run_has_unsettled_effect` covers nested-job effects (5.6).
4. The MySQL call site that knows the definition when creating meta tables; MariaDB generated-column syntax (4.2).
5. Whether `aip-migrate` ever drops a managed table when the declaration is removed (4.1).
6. Registry/spec-parity tests around `WIRE.COMPENSATION_FAILED` text (8).
7. Exact package name of `engine/aip-transport` for `cargo test -p` (imports say `spike_v6_transport`).
8. Whether `lock_timeout='2s'` on the run lock makes an operator command collide often with a busy sweeper (expected rare; the command reports a retryable error).
9. All `.aip`, JSON and SQL in this document are illustrative, not compiler- or database-checked.
