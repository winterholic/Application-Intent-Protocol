# DATA-04/06 — ordinary copied bounded Text before PostgreSQL physical coercion

Status: precise ordinary dynamic Text correctness repair for currently
supported PostgreSQL storage/adoption, not complete DATA-04/DATA-06/BIZ-04,
new write grammar, authorization, new default authority or MySQL support.

## Actual baseline and causal defect

Exact current linked ordinary runtime866fa5cfad56eecfec422d0a359cb44c39a48bac
SHA256 137aa5fcf60c72d3199b7a63a0dc6ddee72830bcdbc1bc32dc93eaa5c149e401.
Private initial diagnostic source d685b70fda1bc8e63607ced7903b750964b65ccf
tree b6acc0c9692a21a4c587f2f49ece826fb4344f81. Adopting existing PostgreSQL
`varchar(3)` with declared `Text(1..3)` already succeeds; introspection,
plan, provision, real generated TS/Python/HTTP and SQL use that same matching
logical/physical domain. First 4/4 diagnostic aborted at the real
`CLIENT.WRITE_UNSETTLED` exception on the first normal overlength case,
not a successful refusal envelope. Raw log SHA256
708a4eda9259f41e8ada3f352f2a0c5c3b4fe4ddd1daf210d816b283b693b06a.

Adjusted diagnostic catches the actual exception and compares raw HTTP,
TS SDK and Python SDK for every ordinary path, then uses separate
fixture-owned trailing-space values. Exact private source
1122dab11aad9be22b9cf27520a1c6a515969d4b tree
657db647f1335f0a659af5ca92a3cf7837894485. Actual 4/4 diagnostic assertions,
19.953s, both ID wires, real PG17.12. Confirmed:

* 8 upper-limit violations/wire (dynamic direct update, internal create,
  internal update, compose copied title/nullable note) raw `WIRE.INTERNAL`
  with SQLSTATE22001; both SDKs throw `CLIENT.WRITE_UNSETTLED`. Business
  state, journal and audit remained unchanged. 8 logical lower/numeric
  controls/wire correctly returned BAD_VALUE, valid Unicode/null/replay
  controls passed.
* More serious: 5 trailing-space overlength copies/wire (direct update,
  internal create, internal update, compose title and compose note)
  actually **committed** `abc `→`abc`, `xyz `→`xyz` or `qrs `→`qrs`:
  four Unicode scalar source values silently coerced to three in the matching
  physical varchar. The post-DML logical check saw only the truncated stored
  value; the accepted journal committed. This is data loss, not merely
  a diagnostic classification or SDK type issue.
* All baseline test data synthetic and disposable, zero business/external
  production use. Both clusters stopped with zero non-system schema residue.
  Confirmed diagnostic raw SHA256
  7702d0e8bf21d216472d6501608f6a5a78d9c7a13dceff24c5df51d42e4277d6.

## Exact bounded implementation

Candidate linked source9fc7dfd9b9473190376f161c388743f063051ede tree
cf879bb2822bea3e2c1bfd705725ad016666bd95, based on main5094584d40268e9809c50b4941e83b6ffbde95e4
(tree0c1e536dbff28a3b323f1911486276f619ebebc8, same prior linked runtime as
main3a6dd628 fast evidence). Only product writer
`engine/aip-write/src/lib.rs` blob82a1df054018972fbc2ee4c8a889cbae88277c6f
changed. The ordinary dynamic Text target eligibility (existing declarative
path, plain/unprotected target, declared non-null/nullable and logical
Unicode scalar length) is reused for a raw-source predicate. Existing
post-DML declared-domain checks remain; literal/input/default/encrypted
paths, ordinary numeric guards, native MySQL, policy language and adapters
remain unchanged.

Same-statement MATERIALIZED source checks on already judged/locked direct
targets and exact internal parent/child pairs/snapshots or existing create
source sets. An invalid raw source gates all DML in that statement; the
existing BAD_VALUE/result flag and rollback contract apply. No independent
race-prone preflight, new SQLSTATE error mapping, or policy reevaluation
before existing target checks.

Compose uses the exact authorized materialized candidate before physical
coercion. Managed pre-insert final allow and externally provable
row-independent literal/numeric bare actor-null policies can suppress
invalid insertion safely. Other external policies carry the raw candidate
boolean with the existing result and judge it only **after** the full
existing persisted-row allow (including omitted database defaults). Thus
silent physical truncation cannot commit if the raw source violates the
logical domain, and a stored-row denial still returns FORBIDDEN ahead of a
value-specific verdict. A stricter physical 22001 error *before* deferred
full persisted-row authorization retains old INTERNAL/unsettled behavior;
reclassifying that before authorization or evaluating DB-owned defaults a
different way remains BLOCKED_DECISION. No universal varchar/type adoption
error remedy claimed.

Actual locked/offline Rust/Cargo1.101.0 product build PASS53.07s,
immutable binary SHA256 b1e435050a33658b0ba908d7cd9be103e751233fb951fc6229acf7670d3ed799;
build log SHA256 501761093ac953d3d679e664a25e1224f5c9d6e5c361db9b82f78b802166a9e6;
exact source patch SHA256 ac0ac16a433d245e69f547ab901022006f9da4da83b2585b8b0114187e817b4e.
Pinned workspace format and source diff check PASS. Standalone writer unit
wrapper NOT_RUN locked offline aws-lc-rs v1.20.0 dependency unavailable
before test; no pin updates or false unit PASS.

## Actual verification

* Initial candidate standard suite 8/12 pass: complete external default/auth
  matrix4 and compose TEXT/VARCHAR4 actual PASS. Assignment4 failed before
  requests because a fixture-local `const once` shadowed the imported
  Node lifecycle helper. Retained raw failure log
  b8f145b314355731effe89aaa81682cf726d01e2e6d74713fdb34d4244000896,
  zero residue. Only corrected that local variable,
  source7f6f13c6de6efade702b9261c93a06a86a6997c4 tree
  96b33b714e8a8be68380f601e246d6b857bc88a6; linked product unchanged.
* Fresh complete suite actual **12/12 PASS**, 62.708s, no fail/skip and zero
  residue. Standard existing bounded Text assignment and compose selectors
  now retain physical TEXT and add matching physical VARCHAR(3), both ID
  wires. All 16 formerly wrong upper cases and all 10 formerly committed
  trailing-space coercions now return BAD_VALUE and leave SQL business
  state, audit and journal unchanged, through raw HTTP, actual generated
  TS and Python; lower/numeric controls remain, valid Unicode/null/combining
  values and in-range trailing spaces persist verbatim. Existing CAS stale
  conflict and denied transition precedence, valid repeat unchanged,
  ordinary idempotent replay all preserved. Added external target/default
  dependent auth matrix4: coerced `abc ` denied FORBIDDEN ahead of range;
  authorized `xyz ` raw overlength BAD_VALUE after persisted allow;
  default0 denies even otherwise valid/invalid; default1 valid create/replay
  stores correct DB default. Preauthorization physical 22001 for a nonspace
  upper violation remains historical INTERNAL/unsettled with zero writes,
  explicitly outside repair scope. Log SHA256
  d55180ab15f63021fffb0fb4dfd373bcb7fe43bc6c4217e35df2bbcc74bf93c0.
* Additional exact final assignment test9dfdbeaf0d93d1e0ea3816468b176c59c0a7a3f6
  tree b9e546332229480eb050c4511777f6f58b7a861f,
  blob b0b4f416de88363320e9a8880a6c11e69ac4ea67 adds two eligible parents
  matching one child (one invalid source) to prove old
  EFFECT_TARGET_MISSING precedence before raw-domain check, through raw,
  TS and Python with no mutation/audit/journal. Actual assignment4/4
  retained under both types/wires. Product remains linked9fc7dfd9.
* Final retained actual **34/34 PASS**, no fail/skip, 104.460s, zero
  residue. Includes final assignment four cases above and 12 retained
  native selectors: ordinary-managed-domain-composition-native,
  ordinary-internal-default-composition-native, ordinary-adopted-default-native,
  ordinary-exact-numeric-workflow-native, ordinary-cross-profile-capacity-native,
  ordinary-deferred-calibration-handoff-native, ordinary-direct-loan-bulk-native,
  ordinary-direct-loan-checkout-native, ordinary-direct-loan-concurrent-native,
  ordinary-upsert-effect-boundary-native, ordinary-natural-key-concurrency-native,
  ordinary-cross-profile-analytics-native. Actual PG17.12 managed/adopted
  arithmetic/default/compound/concurrency/idempotency, existing deny and
  rollback behavior retained. Raw log SHA256
  5062205e6b5288a5f9d8dc97a185161f51da79d2398848393f1740be107a5245.
* Every fresh database server stopped, zero non-system schema residue;
  residue SHA256 9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa.
* Exact prior current linked main3a6dd628 fast SHA256
  52b852f717d2c67e4b36b4578f9708a66d383ef85d71d9608a93018a294db423
  (main509 evidence-only runtime equivalent) vs candidate:
  **2548/2548 byte-identical** actual normal generated outputs and catalog
  modes (182 pinned paths × both wires, TS/Python728 + five local catalog
  projections1820) with zero mismatches/refusals; no pin changes/no bless.
  Comparison procedure SHA256 6a31c0ffcac841c6f26f4e3c4d8c7cd689630a4c6fb21939d6ea9e1527a736e4,
  receipt b384ea55194926eeb78db085ce51558cf520a7c4a2cda8a0d92e893d0798d31e,
  log25ebbbbe96e7a08f1fe8cace87a515d697a52c92dd1d5333df8b2175e10acfd2.

Remaining explicitly open: DB-owned default/target-dependent physical failure
before stored authorization, mismatch between physical and logical types,
opaque/protected fields, other adapters, broader default/grammar/authority
decisions and full RC/release. Existing mandatory selectors retained and
new authorization test additive. No claim population-wide product approval.
