# DATA-02 / DATA-07 — round-trip existing stored PostgreSQL Time cursors

Scope: repair of an existing ordinary keyset paging contract, not new Time
write/filter grammar, authorization/policy, scalar type, wire format or
adapter capability. Corrected generated read output may be echoed as a
declared PostgreSQL Time sort boundary in direct or relation keyset reads.
No SDK source/generator edits, no canonical pin changes, no release.

## Actual baseline before code

Baseline private source4ce242549e4534c78c92f5e6763df1625e71b30a tree
5fd1572d7f6999b6df521cce6f648e2c1bd10bb9, manual fixture blob
5cfed6db24f0bdcdc5e8e3e275c5b3eb7e3a905f. Actual linked current window
runtime0431fb033baf7454426bebe60f9a45af0b5e29d1 (before unrelated Python
ordinary receipt change), SHA256 aff6faf0a9ff6621220c19b9bc0b8e1439cfa116b03adf2af7d74e1f12003ee1.
Legal ordinary HTTP create accepts four-digit AD Time inputs with offsets
that normalize to the existing UTC stored read outputs
`0001-12-31T22:30:00.123456+00:00 BC` and
`10000-01-01T01:30:00.654321+00:00`. They are present in the actual
PostgreSQL rows. Full actual generated TS/Python reads agree with independent
SQL. However 14 legitimate returned boundary echoes per wire, direct and
relation sort ASC/DESC including tied values, all refused `WIRE.BAD_VALUE`
through raw HTTP, TypeScript and generated Python: 28 boundary cases ×3.
Normal/null 12 cases per wire pass, generic Time create/equality filter
still refuse these extended input strings. This breaks next-page continuity
without any malformed or fabricated stored rows. Actual diagnostic test
2/2 (expected baseline refusals), 12.604s, zero residual schemas.

First fixture attempt2/2 failed the SQL oracle equality before testing the
cursor: the local psql default timezone was Asia/Seoul while existing service
output is UTC. The fixture corrected only the independent SQL session to UTC.
Retain initial log SHA256 708f06a03b84262c68246adfdbc20ef9bf51cef14887ca8ee05035ea5ea79a8a
and true baseline log SHA256 981c3f9f82627c8c69dc125d6c6966753186d2553f519c59e66b4570a13a24bd.

## Narrow product repair and exact identity

Base main202e29e2413c05222efd2319fae8a4f8b6ccc56a tree
b00d30f1a897013020cfa19d8052059847ff1981 includes preceding optional
Python receipt improvement. Candidate actual linked source866fa5cfad56eecfec422d0a359cb44c39a48bac
tree6d2b0521760f02f61d4f44a8e9ff123e4f31b21e:
- `engine/aip-read/src/scalar.rs` blob c6e5a371d749f62bc260fe6b58944b773633eb4a: only private exact Time cursor echo parser and unit controls, ordinary Time parser unchanged.
- `engine/aip-read/src/plan.rs` blob 619c9f6687c5fd2da1cf797b69e7039bf8267d32: only non-null `after` boundary path after declared Time sort/ordinary existing checks, PostgreSQL only. Uses existing parameterized timestamptz cast; normal fallback unchanged, no string interpolation or policy change.
- Recognized existing stored Time read domain: two boundary years (10000 AD, astronomical year0 rendered 0001 BC), exact ASCII uppercase T, valid Gregorian calendar and clock seconds 00–59, optional 1–6 fractional digits, explicit UTC +00:00 and exact BC marker. No other extended year, offset or format enabled. MySQL path always uses historical validator.
- `product/tests/ordinary-time-cursor-echo-native.test.mjs` blob aa80be7e469d736c2d70bc55a151894736459fcf, additive standard native selector. Final selector reconciled against main4b0e4d5de87826755ffabe626a9de8296c23457c tree4e11e408768db3d7515fa4152e22c792313146a3, which adds only independent commissioned fixture/evidence/selector. Both selectors retained.

Pinned Rust/Cargo1.101.0 actual `cargo build --locked --offline -j2 -p aip-cli --bin aip` PASS47.47s,
immutable binary SHA256 137aa5fcf60c72d3199b7a63a0dc6ddee72830bcdbc1bc32dc93eaa5c149e401,
build log SHA256 aa02de12caa19eb1d56f879214deb3e48fdf4bc87ee3a5b1e2a13432472d96c9.
Exact source patch SHA256
4e1628ca1379e0eea11193943215f7c68a4564ff297d5c23be79c39347263c80.
Pinned workspace format and git diff --check PASS. Standalone Rust reader
unit wrapper NOT_RUN: locked offline aws-lc-rs v1.20.0 unavailable before
tests, no pin update. Actual product integration controls below independently
exercise all previously refused boundary values and malformed forms.

## Actual candidate and retained coverage

- Actual new native2/2 both decimal/safe, real PostgreSQL17.12, 15.030s.
  All 52 direct/relation ASC/DESC next-page positions (including prior 28
  extended boundary refusals and 24 normal/null controls), each through raw,
  TS, Python, now exactly matches independent SQL (156 calls). Both generated
  SDKs independently perform complete page-1-to-end walks using only the prior
  returned keyset, with duplicate Time ties, null/absent relation and both
  recognized boundary outputs: no omitted/duplicate rows. All 76 malformed
  cursors (19 shapes ×2 direct/relation ×2 wire modes, each checked raw+TS+Python)
  remain WIRE.BAD_VALUE including invalid year, BC marker, date, clock,
  fractional precision, offset/format and malformed text. The exact two
  extended storage outputs still refuse as generic Time create/filter input
  (both wires); legitimate existing HTTP creates7, journal7; no hidden writes.
  Native log SHA256 2484951fc74e0e0f3cd80e991f68fb7a1e835c65da3b2cee83fa84e4505ddba8.
- Actual retained native30/30, 0 skip/fail, 68.867s in a fresh isolated PG17.12.
  Existing 9 selectors: ordinary-observation-keyset-native, ordinary-boolean-tree-keyset-native,
  ordinary-nullable-where-native, ordinary-report-utc-boundary-native,
  ordinary-cross-profile-analytics-native, ordinary-depth4-affiliation-native,
  ordinary-archive-cabinet-pages-native, ordinary-window-sidecar-native,
  ordinary-counter-int8-native. Includes explicit DST calendar and both wire
  signed/grouped Int, nullable relation, cached deep projection, cross-profile
  analytics, existing window request validation. Regression log SHA256
  dbf3a74a6b1802fc2a5dae44664cebc6eea7f55738dfe596d86e4e7761a182cd.
- Every baseline/candidate/regression disposable native cluster stopped with
  zero residual non-system schemas; residue log SHA256
  9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa.
- Exact current prior linked3ea2ce2a (main202e equivalent runtime)
  SHA256 75881d9ba63104c2d810f580f8d2ce3b8fbc4ee04edf1f35985bcdd590ef0514
  versus candidate: all 2548/2548 actual default outputs identical at
  182 pinned definition paths ×2 wires, generated TS/Python728 plus five
  catalog modes1820 (default/public/canonical/aggregate/write), zero
  mismatches/refusals. Existing comparison script SHA256
  6a31c0ffcac841c6f26f4e3c4d8c7cd689630a4c6fb21939d6ea9e1527a736e4;
  comparison receipt b384ea55194926eeb78db085ce51558cf520a7c4a2cda8a0d92e893d0798d31e;
  log SHA256 8b2f588d07230b06746fafd4a708c51843bfd713e4f4ab9d73df801db193365d.
  No bless. This is actual linked corpus byte comparison, not a standalone
  unit/golden wrapper success.

Remaining scope: full DATA-02/07 criteria, explicit application timezone
grammar, storage types beyond current contract, MySQL live verification,
all RC/release gates remain open. No unsupported features declared complete.
