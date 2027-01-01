# DATA-01 private managed typed scalar implementation checkpoint

**PRIVATE WIP / feature-on link, paired static and managed native PASS; default-off same-source build and broader compatibility/adapter proof NOT_RUN. Default OFF in source.**
Exact base main 7aef9629dc189147f98bfa51ad4e3cd60ea72765 tree
1b8ffa1757cb0dfc01200df58e5f6a4b8b88228a. This is private development,
not product acceptance or a release/public language decision. No change
to canonical checklist status, no main integration. Earlier private design
and isolated lexical/domain/SQL feasibility proof: 74281814d7f3f292f9ecd1873722c619379604d7.
Those are not product compilation or managed database evidence.

## Actual source prepared

- Cargo private opt-in `aip-cli/prospective-storage-scalars` forwards the
  feature to `spike-v1-fixture/prospective-storage-scalars`, an otherwise
  empty default feature set. Existing accepted definitions and their old
  name resolution are not changed by explicit namespace parsing, even in
  candidate build. Default feature OFF retains the old X.Id parse path.
- New field-only syntax `Scalar.Int64`/`Scalar.Float` (nullable suffix
  permitted), canonical existing DTO type names and explicit persisted
  marker `storageScalar: true`. Bare resource Int64 and enum Float remain
  legacy references; Scalar.Id remains old identity spelling. Do not
  automatically enable namespaced parameters/DTO/aggregate result types.
- Existing ordinary direct managed create/patch/expect validation uses
  shared scalar literal parse. Signed exact Int64 decimal string bound to
  bigint, finite binary64 JSON number bound to double precision. Float
  preserves parsed native finite numeric value; no explicit signed-zero
  normalization is introduced. The choice of representation for zero and
  cross-language zero semantics remains unratified, and native test
  records the actual behavior rather than imposing a public zero policy.
- Actual managed DDL source adds bigint and double precision with explicit
  finite CHECK using the earlier raw SQL design; no existing DDL path
  changes. Candidate Int64 read projection and direct ordinary audit
  snapshot use exact decimal-string encoding. Audit authority/location,
  SQL parameters, row judge, existing direct input/receipt/transaction
  semantics and old scalar output paths remain unchanged.
- Direct numerical filter/sort/cursor uses existing physical typed
  predicates; no aggregate-keyset extension. General new fields remain
  private and unverified. Explicitly reject candidate resource compose,
  upsert, aggregate, window/report, direct delete, ordinary effect edits,
  internal/where apply target, candidate unique, database-default,
  range/encryption, primary id and cross-resource create/update/compose
  targets; no new unsupported DSL assignment path. Existing old
  definitions unaffected by these guards. Shared read/write paths need
  actual verification.
- Fresh managed init only. New/old prospective facts reject migration
  planning, external PG/MySQL adoption explicitly refused, read plan
  refuses nonmanaged or default-off candidate facts, scalar literal
  admission checks explicit marker/managed context. Managed MySQL feature
  remains unaccepted; no adapter parity claim. Existing authentic
  deployment/facts verification unchanged for prior definitions.

## Prepared exact actual test package (not executed yet)

1. `product/tests/manual/prospective-storage-contract-baseline.py`:
   requires three immutable SHA-pinned CLI binaries (current old source,
   same candidate source default feature OFF, explicit private feature ON).
   Candidate old collision/identity catalog both wires and generated
   TS/Python outputs byte-identical across binaries. New canonical facts
   and managed-init check agree across all five A/E/H authoring forms.
   Both old and default-off new syntax refuse. Negative field shapes
   (bare types, unknown case, range, invalid primary identity, unique and
   database default) remain explicit failures. Extend old existing 182
   corpus differential across both new build modes prior to any proposed
   public integration.
2. `product/tests/manual/prospective-storage-managed-native.test.mjs`:
   explicit feature-on CLI, neutral disposable managed PG fixture,
   actual generated TS/Python, raw HTTP both ID modes; SQLite/mocks/DTO
   alone not substitutes. Service DDL/catalog columns and finite check,
   raw bigint and Float bit oracles, exact typed direct create/read,
   ascending/descending/null/tie keyset pages with ID tie-break, direct
   filter, invalid typed values and physical 3 nonfinite refusals,
   explicit nullable values, CAS and same-key replay, ordinary denied
   and late bundle rollback, audit string projection, restart replay.
   Raw -0.0 records stored sign/typed read observation only. No public
   Float zero policy acceptance. Mandatory test wildcard unchanged.
3. Remaining before product gate: actual installed SDK strict typing
   positive/negative, default-off generated/runtime corpus parity,
   supported old ordinary native regression (including current literal
   fidelity/rollback), source review of every newly admitted path,
   actual both-wire fresh candidate native managed proof, explicit
   unsupported adoption/migration/adapter controls.
   Feature-on and default-off builds have not been run; compiler
   correctness is NOT_RUN. MySQL native and prospective adoption remain
   NOT_RUN / out of this first package.

Actual local source-only checks: pinned rustfmt of changed source files,
`git diff --check`, `node --check` native source, Python byte-compilation
of static test source. No Cargo command was run in this private package.
No new product support claim. Build one coordinated feature-on candidate
only once resource lease and independent scope approval exist:

```sh
cargo build --locked --offline -j 1 -p aip-cli --features prospective-storage-scalars
```

Keep immutable exact binary evidence. The default-off candidate build
must be separate and byte/canonical compared; do not clobber either
binary or claim default-off parity based only on source. Use actual
official pinned toolchain, one shared Cargo lease, no hosted RC/release.

## Independent source review hardening (second private source)

The initial source checkpoint cb18291898bf22b9ab317e5c365d86d8f97d552f
was reviewed source-only. The subsequent private patch narrows the feature
further, not broadens it:
- Real legacy `Scalar.Id` operation parameter (resource Scalar) added
  to the old-name collision fixture. Already executed on immutable prior
  current runtime e4e52cea...: both wire catalogs resolve its target as
  kind Id of resource Scalar (decimal JSON string and safe JSON integer).
  Actual old-only log SHA256
  1b5559a527ef70c29c7bd6ebed13769b3e022d588f8630972ea3c793bad77e77.
  All new-source/default-off/feature-on byte comparisons remain NOT_RUN.
- Existing operation/extension implicit read semantics mean checking only
  explicit grants is insufficient. Candidate-containing applications now
  fail closed for **all** operation/extension declarations in this first
  private slice. Candidate values also reject arbitrary expression paths
  (including policies, copy/effect/arithmetic terms); existing ordinary
  authority based on legacy fields and direct declared select/filter/
  sort/create/patch/expect remain the intended scope. No old app is
  restricted absent explicit candidate fields. Mixed worker/operation
  applications need deliberate later product implementation/proof.
- Existing generic `scalar::parse` and `json_scalar` are no longer
  modified. Separate compiler-marked stored-field parser and projection
  helper are called only by direct declared read filters/cursors,
  ordinary field writes and eligible root/nested field projections.
  This avoids changing existing DTO/operation parameter/result behavior
  in a feature-on build; actual old corpus remains a required gate.
- Candidate-only unsupported adapter facts preflight exists at MySQL
  serving/adoption before adapter connection. PG external adoption
  rejects candidate fields before business DB connection; general old
  adoption and config/auth precedence preserved. Fresh-init-only
  migration also rejects incoming candidate facts before connect, and
  rejects retiring/migrating already deployed candidate facts at the
  existing marker snapshot. No new current public adapter registration.
  Native fixture includes an explicit local unserved-port config for
  PG external refusal; actual MySQL feature-on no-connection test needs
  a separately available official MySQL build/adapter path, NOT_RUN.
- No public signed-zero normalization added: the actual managed test sends
  raw JSON -0.0 explicitly, records stored float8 sign and typed numeric
  zero sign observation, then replay after service-only restart. No
  normative signed-zero result asserted other than finite zero.

All changes remain private and default OFF. Actual candidate product
compiler/native/SDK/adapter verification is still NOT_RUN. No Cargo
invocation in this package or release claim.

### Feature forwarding correction before compile

Static TOML inspection caught that aip-cli's direct definition crate entry
is a **dev-dependency**, so forwarding through it was not a valid normal
runtime proof. Corrected private normal dependency chain:

`aip-cli/prospective-storage-scalars` →
`aip-service/prospective-storage-scalars` →
`spike-v1-fixture/prospective-storage-scalars`.

Actual static manifest path/feature assertions pass, all three default
feature lists empty; no new dependency or lock change, no normal production
selector references the private feature. The previous source checkpoint
remains NOT_RUN, not a runtime proof. Candidate compile itself still
NOT_RUN until exclusive Cargo allocation. A future decision to ship a
feature would also need deliberate production/all-features-profile review.


## Actual feature-on compiler and paired compatibility phase

Exact runtime source checkpoint 1fccbdce37425fd2f992285a1f297154445feb46
tree fed985447bb114c17c29f184e1bdb87b8ea73c47. Actual official pinned
Rust/Cargo1.101 locked offline j1 feature-on CLI link PASS, 1m19s;
no renderer or parallel Cargo. Binary SHA256
e2bfe24687d94f8fb50b67810b73c6a36c0a65c11a0d1baf1316f029454ebb06;
build log 359431fb71fb2675cb15fc48987ab780b8dbd214c17186ef3cb342509c403b12;
raw build archive 7c86cdb81e857ba58e75ed3f2c539e7cdfa2f9edc0ab009e073a4e37d1e47c13.
Watchdog polled capacity with 500 MiB stopping threshold; linked
successfully, then actual /tmp fell to 485 MiB at completion. Cargo
released, all further build/PG work paused under capacity rule.

Actual lightweight static phase used independently linked formal baseline
b1fa97b5189188192ddcda8f229924b8953576c4736be1c7d8fb26827b790524
(exact current 9046 source; production compiler before candidate
equivalent to candidate base). Updated explicit two-binary phase manual
source blob b2761503453fe37ba9d2bca8052828244a03ece4. Results PASS:
- Actual existing formal baseline refuses new namespaced syntax in all
  five authoring forms. Feature-on compiler check including
  `--for-postgres-init` accepts each form.
- Both ID wires canonical new five-form catalogs agree on exact execution
  digest d507180601aed9ddbdb2aab9f5c2a2c2d09d37cba600e706cec700512bd35f7b
  and per-wire canonical fingerprints. Int64 descriptor decimal string,
  Float finite binary64 JSON number; identity remains appropriate to
  chosen ID wire.
- Legacy resource Int64, enum Float and genuine Scalar.Id input
  canonical catalog bytes identical baseline/feature-on in both wires.
  Normal generated legacy TS/Python binding bytes identical in both
  wires. No full 182-definition corpus parity inferred from this scoped
  fixture.
- All nine explicit negative candidate definitions rejected, including bare
  names, wrong case, range, primary identity, default, unique, expression
  path and mixed operation.
- **Default-off same-candidate-source build and full three-binary
  differential NOT_RUN** (not substituted by formal baseline).
  Native managed PG, actual stored create/read/write/CAS/Float bit
  evidence, raw zero and restart/rollback/adapter fences also NOT_RUN.
  Existing standalone physical feasibility proof remains separate.

Actual static log SHA256
a686960fd639ed119aef0ca316317f8852ddca737c5632037c08948cefe20a76;
static exit0. Worktree and all product sources unchanged from exact
linked private commit; later manual phase script/evidence only.
No public/main integration, deployment, release or checklist status
promotion.


## Actual private feature-on managed PostgreSQL native vertical slice

Exact production runtime source 1fccbdce37425fd2f992285a1f297154445feb46
tree fed985447bb114c17c29f184e1bdb87b8ea73c47, linked feature-on binary
e2bfe24687d94f8fb50b67810b73c6a36c0a65c11a0d1baf1316f029454ebb06.
Native fixture source e325b10b9fe48888a97053d90b1d48942c75e781.
Before database execution the exact fixture definition actual
`service check --for-postgres-init` PASS: execution digest
2470752ecdcab63d442c2b7196e5dad33c007bb67855cde183afee6c048e7f0e.
Actual generated TS/Python bindings (decimal and safe respectively):
596a997102815139cdad4ded308553baa9cf4fb776afd2c4f31cd5fa94e11c03,
7a01ca1c7f98c50250901e16401fdf518be3fe1adc1d4a7e5c0d571ec9a09ef1,
b53edc5063e0a0a6c9a447f9a1d2cedd7a1fb3772a0b911419fddba8118f7255,
2cd630addb928f24478e89712a81258644484e831b178b3ed2bdd4f2be71c4ee.
Generated counter string/str, amplitude number/float nullable are
observed in actual default-generated files of the feature-on binary.

Actual fresh local disposable PostgreSQL17.12 UTF8, Node24.24.0,
Python3.12.16, raw HTTP and real generated source SDKs. **2/2 PASS**
(decimal/safe ID wire), zero fail/skip/cancel, 7.175s. No watchdog
stop and exact schema residue zero, clean PG stop. Observed:

- Actual service-generated PostgreSQL bigint counter NOT NULL and
  nullable double precision amplitude; actual finite CHECK plus primary
  key in physical catalog. Direct physical nonfinite NaN/+Inf/-Inf
  rejected independently of application values.
- Exact signed bigint string preserved at both i64 extrema and
  +/-9007199254740993 in SQL/raw/TypeScript/Python; actual Float
  binary64 bit oracle at both finite maxima, +/-0.125 and smallest
  signed subnormal, nullable values. Direct eq/range/isNull and
  repeated ASC/DESC nullable keyset pages equal numeric SQL order
  without duplication/omission.
- Direct create/patch, Python create+patch, null/omission in ordinary
  input, nine wrong JSON/value shapes refuse without business/audit/
  journal change. Existing definite stale CAS and denied operation,
  late ordinary bundle failure roll back all previous steps, corrected
  ordinary receipts and same-key service restart replay settle as
  before. Audit counter values actual JSON strings; other audit
  semantics reused.
- Private external PG adoption request with local unserved port
  definitively refused as unsupported prospective storage rather
  than a database connection error; no namespace creation. This
  proves the specific PG external guard, not MySQL runtime, general
  adoption or any migration support.
- Raw JSON -0.0 stored exact binary64 negative-zero bits
  8000000000000000, generated TS read returned negative zero
  (`Object.is(value,-0)` true) in both ID modes. This is observed
  behavior of this source/runtime only, not approval for a
  public cross-language signed-zero policy. No explicit normalization
  or new default behavior is enabled.

Raw native log SHA256
de5530ce56f165018594628458ddfea912a70a4ab1a7fade7930d30ee7cf749d;
server log e6b4cae3ce7030237b79be74e206e9d5a8f4dec7bb6f833d46cecbbc701c37b3;
archive ed5f43ea4d0a645c350e245b2a807dc76a22d75c7435067778e15b28dbb06568.

Still NOT_RUN: separate same-source default-off binary and full old 182
corpus/old native regression against both new build modes; installed
SDK strict compile/type negatives, managed migration/restore,
adoption and MySQL feature/runtime proof (the latter intentionally
unsupported), broader operations/aggregate/effects/worker paths and
official release. Do not promote checklist or main/public language
acceptance; private feature remains default OFF.

## Queued exact same-source default-off and complete portable comparator

No further Cargo or PG while the separately allocated renderer is active.
The private feature-on native boundary is verified; the separate clean
default-off corresponding product source and broad old corpus still need
actual proof before any discussion of product integration.

On explicit exclusive Cargo allocation, first verify the same original
production paths from 1fccbdce37425fd2f992285a1f297154445feb46 (source tree
fed985447bb114c17c29f184e1bdb87b8ea73c47). Later private changes are only
manual comparator/evidence, not linked production source. Use the same
pinned official Rust/Cargo1.101 cache and shared target, CARGO_INCREMENTAL=0,
dev debug0, one job, no inherited prospective feature:

```sh
cargo build --locked --offline -j 1 -p aip-cli --no-default-features
```

Preflight actual disk and coordinate the renderer/other workers; do not
start on inadequate capacity. Monitor the agreed /tmp<500 MiB or workspace
<350 MiB stop conditions, preserve the first actual compile error/log, no
automatic retries, and never delete the shared target or toolchain.
Copy default-off linked binary to a distinct immutable workspace path,
hash/archive binary/build receipt, preserve the existing immutable
feature-on e2bfe246... and independently linked current baseline b1fa97b5....
No default-off candidate binary was linked in the feature-on phase.

Then run the already prepared `prospective-storage-contract-baseline.py`
with phase `complete`, all three binary SHA256 values explicit. Old
collision canonical and legacy generated byte equality, explicit new
namespaces refused by both baseline and same-source default-off, feature-on
five-form check+catalog remains coherent. This verifies the actual
default-off artifact rather than assuming source guards are sufficient.

Full old corpus manual comparator
`product/tests/manual/prospective-storage-old-corpus-differential.py`
blob 52c0cf96ea200aa0561b21e532b19805445ef051, **source syntax checked,
execution NOT_RUN**. Uses exact existing 182 legacy/canonical pin file
keys, both decimal/safe wire modes, seven modes: normal generated TS
(with pinned ./generic.ts SDK import), Python, default/public/canonical/
aggregate-request/write-request catalogs. No AIP_BLESS and no external
requests. Old/candidate stdout, stderr, exit and generated bytes compared
in identical workspace scratch paths, and each binary's canonical/legacy
scope pins, execution digests and TS module SHA checked against
the existing pin files, not re-generated expected values. Feature-on phase
2548 binary-pair comparisons; complete three-binary phase 5096
old-vs-new comparisons. Explicitly reports failed commands/mismatches,
no hidden skips and no success solely from equal failure. Limit one or
two pure CLI workers as resource lease permits. No need for another
large Rust test-profile link just to check these pinned outputs.

Expected complete run:
```sh
AIP_PROSPECTIVE_PHASE=complete AIP_CORPUS_JOBS=1 \
AIP_BASELINE_BIN=/absolute/old-aip AIP_BASELINE_BIN_SHA256=<verified-hash> \
AIP_DEFAULT_BIN=/absolute/same-source-default-off-aip AIP_DEFAULT_BIN_SHA256=<verified-hash> \
AIP_CANDIDATE_BIN=/absolute/feature-on-aip AIP_CANDIDATE_BIN_SHA256=<verified-hash> \
python3 product/tests/manual/prospective-storage-old-corpus-differential.py
```

Use dedicated workspace TMPDIR; archive actual raw output/exit and
failed cases. Strict installed SDK typing and retained ordinary native
regression remain separate acceptance checks. Even a clean complete
portable result would not approve new public storage syntax, Float
zero policy, migration/adoption, MySQL, mixed operation/effect paths
or formal 1.0 release. Candidate remains private default OFF.

### Actual feature-on old corpus after environment recovery

First low-priority execution was interrupted by cloud disconnection; last
observed 79/364 source-wire tasks, 553/2548 comparisons and 1422 pins,
no observed mismatches. That incomplete run is **NOT_RUN** for the full gate.
No cause of the reset or relationship to quota was established.

After normal root-coordinated reattachment, from clean detached source
0036d09a07bda2dcc62c7a955937a9b308e3a1dc tree
3d4c353c76a792e59a8fe6dde9bc21a3adc5e34f (unchanged production sources
from linked1fccbdce), restored exact binaries from durable Library:
formal old b1fa97b5189188192ddcda8f229924b8953576c4736be1c7d8fb26827b790524
and feature-on e2bfe24687d94f8fb50b67810b73c6a36c0a65c11a0d1baf1316f029454ebb06.
Both checksum-pinned, actual --version. Fresh complete feature-on phase
with nice19, one CLI worker, workspace TMPDIR, no provider/database access,
no Cargo and no changed pins: exit0, **2548/2548 pairs and 6552 pin checks,
0 command failures, 0 mismatches** (182 definitions × 2 ID wire modes ×
7 modes). Actual wall 69.17s. Raw complete log SHA256
b92b4d4bae867b50bb7cde44b398ba869bc0e37cf852ff3fc510ed7b7e6bc504,
Library libfile_05b77222682481918f0ca1cfee51097f. This is observed evidence
for feature-on compatibility of the pinned old portable artifact corpus,
not native old runtime regression or new public contract acceptance.
Default-off same-source actual linked binary remains **NOT_RUN**;
recovered official pinned toolchain has no existing compiled target cache.
Another root-coordinated quiet build lease is required, and default-off
cannot be inferred from the feature-on success or independently linked
old baseline. No production change or main/release action.

### Actual same-source default-off and complete three-binary portable gate

Root allocated one exclusive pinned incremental build after recovery, from
local clean evidence-only detached 673898ca7fc707d80116d95f666d7dc217976917
(tree 06e161cfc06329ad64eba10ba82d0625800740a0, byte-identical remote
c290227673f93d05be81b492bd6917d1eb72ad89 evidence tree). Diff from exact
feature-on product source1fccbdce contains only this evidence and two
manual test scripts. Actual `cargo build --locked --offline -j 1 -p aip-cli
--no-default-features` with official Rust/Cargo1.101.0, shared target,
watchdog >=500MiB /tmp and >=350MiB workspace. Exit0, watchdog0, 56.49s;
post-link /tmp1.6GB and workspace2.3GB. Actual exact immutable separate
binary SHA256 d702eb0b089df5f29fde6f9673d747f81ef3a36596376c8fea5d315e23f0529d,
Library libfile_06c46f00b22c8191857decdbdc3eb967, actual aip1.0.0.
Build/source/disk logs SHA256 respectively
841e5b200405ac0a80594872823b39f36a166631d3c0939b820106b72f7839ab,
e4e1f67d2217b7cbb6f7266e94435a41704b45cea64835f3beafd25c7e16370f,
eb512da70e5647dba69d54495b66462a8095202a231fae11fc4e2f0c4d58955a.
Raw archive SHA256 66138985d330c6104c78a4f931b4ec022b01006efb38ba1f5f9c80ac2a27d4d1,
Library libfile_9372531237d481919ec3d870d95e97d3.

Actual focused `prospective-storage-contract-baseline.py` complete phase,
three exact checksum-pinned executables old b1fa..., explicit default-off
d702..., feature-on e2bf..., exit0 PASS: default-off and baseline refuse
new namespaced storage through all five authoring forms, old actual
`Scalar.Id` operation and resource/enum collision outputs unchanged,
feature-on five-form canonical facts through both wires and nine explicit
negative controls retained. Raw SHA256
630b5482af56e99a240980ff051a20f0d9a086f84b6e1eb12ff354b494520d57,
Library libfile_3ccc46cc9bc08191bd334f3a1584033f. Cargo released before
full comparator.

Actual complete `prospective-storage-old-corpus-differential.py` phase,
three exact binaries and existing 182 legacy/canonical pinned definitions,
2 wires, 7 gen/catalog modes, 2 old-vs-new pairs each, one CLI worker
nice19 workspace TMPDIR, no provider/database or Cargo: exit0,
**5096/5096 exact pair comparisons and 9828 pin checks, zero failed commands
and zero byte/pin mismatches**. Actual wall99.28s. Raw log SHA256
6071a95362ea21d2be88e1e162362ba01d0325d5bd40020c2e59cd1fa2d50c5d,
Library libfile_99f229e307d88191af7d95d24754fe27. This supersedes the
previous NOT_RUN gate while retaining the initial partial interrupted
attempt and separately verified feature-on result.

The candidate remains **private and default OFF**. This proves old
portable pinned artifacts and explicit disabled type refusal, not exact
full old native regression, installed new-type SDK strict typing,
public format/semantic ratification, Float signed-zero policy, migration,
adoption, MySQL, unsupported combinations, full RC or release readiness.
Feature-on fresh managed ordinary native2/2 remains separately scoped.
No production merge or acceptance status upgrade.
