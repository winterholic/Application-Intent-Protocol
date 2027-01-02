# Public S01 native discussion example — exploratory implementation

This independently authored implementation illustrates the public [S01 requirements](../../../tools/benchmark_kit/domain_registry.json), not a sealed test, benchmark attempt, comparator output or release claim. The original 60 public assertion IDs and complete preregistration conditions remain unchanged. No private fixture/reference or holdout was accessed. No gateway, app extension, Worker, external provider, first-party auth or new runtime capability is required.

## Three source revisions

- `initial/app.aip`: create a discussion and append serial replies, keep stable database identities and independent public business keys, record accepted/declined moderation resolution. A moderator resolves only open threads; new replies require an open parent. Labels are normalized author references, not copies.
- `change1/app.aip`: exactly two added declaration lines introduce archive only after resolution. Existing replies and resolution remain.
- `change2/app.aip`: exactly two added declaration lines permit a participant to update their own display label. Prior replies already reference that participant; later reads project the current label without rewriting discussion history.

These are complete independent deployment snapshots, not a demonstrated in-place migration. Existing fixture CLI initializes each separately, then exercises the full relevant business history in it. For this exploratory native application the serial sequence orders by generated Id; no claim about concurrent commit-order sequencing. Logical ASCII `code` keys are distinct from generated AIP wire Ids (safe-number or decimal-string). Moderator/author policy intentionally uses existing bound principal, no account issuance or external identity test.

## Actual native entry point (required run)

From repository root with the already documented isolated test DB guard, exact built CLI, pinned TS toolchain and installed SDK if selected:

```sh
AIP_BIN=/path/to/verified/aip node --test product/tests/manual/public-s01-discussion-native.test.mjs
```

Six actual planned cases (three snapshots × two wire modes). The shared product fixture supplies the normal disposable test configuration, fresh JWKS, bound synthetic actors and owned namespace; no business rows other than initial participant seed are inserted directly. The test uses actual generated TypeScript bindings with the SDK for create/apply/read, and generated Python read bindings in the final phase. SQL is a separate observer, not an application implementation. Moderation/archival refusals, serial insertion order, duplicate same-key replay, archived view, and no history rewrite receive actual assertions. Source-only NOT_RUN at this checkpoint.

## Transparent authored source inventory

Current nonblank UTF-8 source lines per isolated application snapshot (counted from the actual authored source, before installation or execution):

| Snapshot | AIP declaration | App-specific configuration | Application | Extension | Gateway | Migration | Operations |
|---|---:|---:|---:|---:|---:|---:|---:|
| initial | 38 | 0 | 0 | 0 | 0 | 0 | 0 |
| change1 | 40 | 0 | 0 | 0 | 0 | 0 | 0 |
| change2 | 42 | 0 | 0 | 0 | 0 | 0 | 0 |

Application-specific direct change is +2 nonblank declaration lines in each phase, no other application files. This is **not total deployment configuration**: the existing reusable test harness supplies standard schema, database, wire and issuer configuration and initial participant provisioning; these are fixture/setup, not a claimed zero-cost deployment. New native scenario is 109 nonblank test source lines, including fixture seed and observations; generated SDK, actual measured inventory bytes/hashes, installation, time/tokens and repair cycles are unmeasured until real run. The inventory metadata and this explanation are separate from each snapshot. For independently verified snapshot accounting, run:

```sh
for p in initial change1 change2; do
  python3 tools/benchmark_kit/measure.py inventory "product/examples/public-s01-discussion/$p" product/examples/public-s01-discussion/classifications.json
done
```

## Public requirement mapping (all unscored / NOT_RUN)

- `S01.initial.native.01`: source implements topic/reply/order, moderation state; actual native scenario pending.
- `S01.change1.native.01`: source implements resolved-only archive and archived view preserving prior replies; actual pending.
- `S01.change2.native.01`: source implements current label projection with stable identities/body and no history rewrite; actual pending.
- All three integration IDs (`S01.initial.integration.01`, `S01.change1.integration.01`, `S01.change2.integration.01`): **blocked, exact public external HTTP shape not implemented or exercised**. Native AIP /read and /apply are not substitutes; no hidden gateway.
- Public illustrative reference has provisional current-view replay and literal caller-supplied IDs; AIP same-key replay is a settled write receipt and uses generated wire IDs alongside stable logical keys. This demonstration deliberately does not manufacture current-view replay or normalize the difference into a comparator success. Independent review of actual trace/interface semantics is needed before any benchmark score.

No model/comparator, timing advantage, hidden test, acceptance percent or RC completion inferred.
