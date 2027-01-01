# DATA-01 private managed typed scalar implementation checkpoint

**WIP / NOT_RUN product compile and native verification; default OFF.**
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
