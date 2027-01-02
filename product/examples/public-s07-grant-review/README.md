# Public S07 native grant review — exploratory implementation

This independently authored implementation illustrates the public [S07 domain requirements](../../../tools/benchmark_kit/domain_registry.json). It is not a sealed benchmark, reviewer reference, hidden holdout, actual attempt or release claim. The existing 60 public IDs, preregistration and acceptance conditions are unchanged. No private inputs/expected traces or reference implementation code are used. No external provider, custom gateway, app code, worker or new runtime capability is required.

## Native design and phase changes

- **Initial:** one application owns exactly two identifiable review slots (`first`, `second`). A coordinator creates it with zero completed reviews and both slot states unset. Each assigned principal completes their own pending slot. The same native transaction increments the locked parent's bounded total, sets a Boolean confirmation when the other slot is already complete, and creates an immutable review receipt containing generated Id, application, slot, reviewer and resulting completion order. Unique constraints prevent duplicate slot/order receipts. A completed slot cannot be completed anew; replay using the same settled write key does not create a second receipt. Serial scenario completes the second slot first; the concurrent control permits either actual commit order. Quorum counts two distinct slots/receipts, not necessarily two distinct principals (the two slots may be assigned to one participant).
- **Change 1:** four added declaration lines allow the coordinator to patch the reviewer of an incomplete slot only. Completed reviews keep the original reviewer and stable receipt Id, unrelated slot stays unchanged, and the old assignee may no longer complete the reassigned slot.
- **Change 2:** four added lines allow explicit due-resume transitions for an incomplete and not-yet-resumed slot at a positive supplied logical tick. The current phase exercises a real server process restart against the same disposable PostgreSQL database, derives persisted views from normal reads, resumes a due slot once, restarts again, replays the old settled key and refuses a new resume of that slot. Resuming does not advance quorum or create a review. This is the public pilot's explicit harness action, **not a native background scheduler, a workflow Worker execution, or real time scheduling proof**. The fixture's logical tick is an ordinary bounded positive Int; no external clock or provider is added.

The three files are complete isolated application snapshots (not an actual in-place migration; only change2 proves process restart on its own persisted DB). Reviewer labels are human-readable participant references; this native example uses the existing authenticated principal and coordinator/assignment policy, not the draft pilot's arbitrary literal reviewer-label matching. Two fixed slot labels replace caller-defined arbitrary step IDs. Logical application code and generated database Id are distinct; review receipts use generated stable Ids, not the pilot's caller-supplied review IDs. AIP's idempotent write replay returns an existing settled write receipt, not a reconstructed current view. Exact public provisional ID/replay/conflict/event-journal shape, zero tick, label-only matching, external routes and HTTP response mappings are **not** verified by this implementation. This preserves the distinction rather than inventing a gateway or changing the registered assertions.

## Actual native entry point (required run)

From repository root with exact built CLI, existing guarded disposable PG test configuration, pinned TypeScript toolchain and optional installed SDK selections:

```sh
AIP_BIN=/path/to/verified/aip node --test product/tests/manual/public-s07-grant-review-native.test.mjs
```

Six cases (three phases × two Id wire modes) use actual generated TypeScript binding, actual native create/apply/read, a separate SQL history observer, and generated Python read bindings for final snapshots. The initial phase also submits both reviews of a separate application concurrently and requires exactly two ordered unique receipts regardless of commit order. The shared fixture supplies test-owned DB/service config, synthetic participant seed, bound principal, process lifecycle and explicit logical tick; no review, application or resume business row is inserted directly. New-key duplicate completion, pending reassignment and due-resume coordinator refusal controls check unchanged SQL. All are actual-ready **NOT_RUN** source at this checkpoint.

## Independent authored source inventory

| Snapshot | AIP declaration nonblank lines | App-specific configuration | Application | Extension | Gateway | Migration | Operations |
|---|---:|---:|---:|---:|---:|---:|---:|
| initial | 56 | 0 | 0 | 0 | 0 | 0 | 0 |
| change1 | 60 | 0 | 0 | 0 | 0 | 0 | 0 |
| change2 | 64 | 0 | 0 | 0 | 0 | 0 | 0 |

These are source-only direct counts, not a deployment cost claim. Standard reusable test setup and generated bindings are distinct fixture/generated work. New scenario test is 145 nonblank lines, including synthetic participant seed, SQL oracle, requests/assertions and restart/logical clock harness. Explicit phase changes are +4 declaration lines and no other app-specific files. The initial snapshot already models due fields and false resumed flags from the public draft's initial slot shape; these are anticipatory authored structure included in the 56-line baseline. The +4s are this illustrative, phase-aware source delta, not an unbiased measurement of incremental authoring effort. Actual environment, package installation, inventory receipt hashes/bytes, repair/time/token and comparison metrics are unmeasured.

```sh
for p in initial change1 change2; do
  python3 tools/benchmark_kit/measure.py inventory "product/examples/public-s07-grant-review/$p" product/examples/public-s07-grant-review/classifications.json
done
```

## Public assertion mapping — all unscored / NOT_RUN

- `S07.initial.native.01`: native two-step review receipt/order/quorum and actual duplicate/conflicting-actor controls defined; actual execution pending.
- `S07.change1.native.01`: pending reviewer reassignment with prior receipt preserved defined; actual execution pending.
- `S07.change2.native.01`: actual process restart and explicit due-resume marker persistence source defined; no background scheduling claim; actual execution pending.
- All integration IDs (`S07.initial.integration.01`, `S07.change1.integration.01`, `S07.change2.integration.01`): blocked exact external HTTP shape. Native AIP requests are not substitutes.
- S08 remains a distinct product gap: current PostgreSQL grouped reports support fixed UTC temporal buckets, not a named business timezone, nor strict materialized refresh-cutoff semantics. A client conversion/cache or external worker would not prove those requirements.

No official benchmark score, comparator result, independently sealed acceptance, performance advantage, release state or held-out result is inferred.
