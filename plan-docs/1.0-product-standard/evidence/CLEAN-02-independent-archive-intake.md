# CLEAN-02 — independent archive intake and capacity validation

Status: exact remote-blob native verification PASS, independent replacement candidate; full legacy reference removal remains pending. No product source, fingerprint policy or prior gate changed.
Product build source: d349325ecf7a8db168ae10bbc9b50f31fed20e60; latest integration base 1805eeed003a1f356734ac1e755c28f7ca98a237 contains disjoint test/evidence work. The source changes here are only an original declarative test fixture, native test, additive existing workflow entry and evidence.

## Independent scenario and assertion mapping

Fictional archival conservation intake, independently designed. A paper permit permits one immutable Admission receipt. A Placement is physically removable; a native per-cabinet commit invariant limits actual placements to 500. The cabinet may close. Only visible placements contribute public count and measured mass; hidden rows still consume capacity, and curator identity is field-restricted. This domain does not rely on source-derived personal project code, fixtures, APIs or records.

| Technical condition | Independent proof in the local native run |
| --- | --- |
| Owner-linked admission, unauthenticated/wrong-owner denial, cross-cabinet and closed admission | Five negative requests, exact persisted snapshot unchanged. |
| One-time consumption under concurrency and distinct request keys | Two same-permit, different-slot concurrent requests; exactly one success, one admission and one placement. |
| Replay and durable receipt | Repeat winning key following service restart, exact created receipt and unchanged store. |
| Bounded concurrent physical capacity | 497 hidden fixture placements, then 498 and 499; two distinct valid permits and free slots race at 499→500, exactly one succeeds. Failed atomic bundle leaves no admission. 501st attempt refused, DB snapshot unchanged. |
| Physical removal, owner boundary and replay | Wrong/anonymous removal denied; rightful withdrawal physically removes row and returns changed ID; admission survives; a new re-consumption request denied, restart same-key delete replay leaves snapshot unchanged. |
| Recompute visible count and measured mass without app counter | Fresh native read compared with independent PostgreSQL COUNT/COALESCE(SUM) oracle at each stage for anonymous and two actors. Hidden placements count physically but not publicly. |
| Reopened capacity, closed cabinet | Losing permit succeeds after removal frees capacity; closing cabinet disallows subsequent admissions despite valid unused permit, snapshot unchanged. |
| Public read policy and private fields | Public projections visible; hidden placement readable only to owner; curator field restricted; no policy bypass or new public semantics. |
| Wire representation | Both decimal-string and safe-number fixtures. Generated binding fingerprints are checked during service startup; cross-SDK consumer parity not claimed. |

## Actual execution before interruption

- Actual copied CLI binary SHA-256 ee4ab36dab3b42f838cd8b01703005ad47d9d63dcec2eeb4dbb104fb4c5fc2fc, built earlier from exact product source d349325 under Rust 1.98.1; Node v24.24.0, PostgreSQL 17.12 locally isolated, disposable database; cluster stopped after test.
- Actual local `aip service check ... --for-postgres-init`: PASS, zero advisories, worker not required, executionDigest 35548c34c78283cf9a5fe0650dd11c41ef94c727d0102afdf17603285b808b05.
- Actual local `node --test product/tests/ordinary-archive-intake-native.test.mjs` three consecutive runs: each 2 PASS, zero failed/skipped, **6/6 total** (three independent runs of two wire modes, not six different cases). Early fixture-only corrections: bounded predicate had to reference its row, ordinary integer SUM empty set is zero, and the default read policy applies source row visibility; adjusted the independently designed disclosure policy with explicit public-visible rows and own-curator visibility. No runtime changes or policy bypass.
- Executor disconnected after final tests, before upload/hash. The exact tested files and raw local log were lost from temporary storage. Private Git branch contents were reconstructed from this session's complete authored source and edits. They have not yet been re-executed or independently hash-matched to the lost local files. The local result was initially historical evidence only. The exact remote rerun below resolves that specific blocker. Hosted/manual CI NOT_RUN.

## Remaining removal dependency and compatibility-golden policy

The two old source-derived APP-01 ranking and admission declarations have each been identified by path in all three existing pinned golden corpora: canonical-fingerprints (142 entries), language-facts-digests (142 entries), legacy-fingerprints (141 entries). Two independent replacement candidates now exist. The legacy original-project replay, original source-derived report links and other technical conditions outside these bounded native fixtures have not been silently retired. The old fixtures and their references remain until deliberate reconciliation (including direct original source replay distinctions) is accepted. No history rewrite; product source remains untouched.

Proposed exact corpus procedure, not executed here: at current main, first run all three golden tests **without** AIP_BLESS using `cargo test --locked --manifest-path spikes/spike-v5-sdk/Cargo.toml --test canonical_golden --test language_compat_golden --test legacy_fingerprint_golden` in an isolated checked-out tree and record actual output. Then stage precisely approved fixture removals, preserve unrelated corpus definitions, run the same specific generators with AIP_BLESS=1 in the candidate checkout, compare retained identical-source entries (source SHA; execution digest; all existing wire/scope fingerprints and TS-module hashes) byte-for-byte; reject unrelated changes or unexpected dropped entries. Re-run without AIP_BLESS to validate exact candidate. Any existing same-source contract drift requires a separate owner compatibility decision, not a blanket re-bless. Check archived evidence links and manual release/Verify selectors before removing reference files. No reduction of existing thresholds or mandatory test lanes. Reconcile original report coverage separately; original application behavior is not claimed by neutral fixture success.

CLEAN-02 remains in progress, CLEAN-03/04 not promoted. RELEASE_BLOCKED remains unchanged.

## Exact remote rerun after interruption

Fetched four files at private checkpoint 5da0df7c2924c720787b3f597dc3092ad927153d through the authorized repository connector and verified all four native Git blob SHA-1 values before executing:
- fixture fbb8fb8c67f40c5ad8abfcf3fcb0d05b702ba43b and test ccc01383189f384c797c86663040062dfa371888.
- service-fixture helper 55395d8ccce71380697c634f3a617f59ed24f019 and postgres guard fc79ec7f0807dcc9dfadf42e4c30f0f6c3f07bb4.
- Exact main 1805eeed default-feature CLI built by the other recovery worker, Rust 1.98.1; copied durable executable SHA-256 8d33fbd9df3c47d2f0966f3c80de8468eb5c03475151e817c7ed75d2e59c9339. No product implementation changed in this candidate.
- Actual admission PASS, zero advisories, workers.required false, exact digest 35548c34c78283cf9a5fe0650dd11c41ef94c727d0102afdf17603285b808b05 (equal to pre-interruption digest).
- Node 24.24.0 + isolated actual PostgreSQL 17.12: three repeated executions of both ID-wire tests, **6/6 PASS, 0 failed/0 skipped**. Zero fixture schemas remained; cluster stopped. Raw durable local receipts SHA-256: admission 636ee38eca23afebdf7674b9d135bcafbd8b8861fc54c29675d01e639594eb17; native log 2217e37572d4f89afc7b9dbe03ea44cab8e631b354597b2ea15f607825559437; cleanup 9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa.
- Existing three unblessed compatibility golden tests baseline attempt on exact clean 1805eeed, locked offline, blocked before execution by missing public aws-lc-rs v1.20.0 dependency (no golden edits). Separate authorized locked registry fetch/test attempt in progress; not a PASS. Full RC, hosted workflow, provider and original application replay remain separate.
