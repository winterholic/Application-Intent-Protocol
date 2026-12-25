# G02 CORE stabilization actual bounded native product evidence + remaining Rust batch

Current reference main ece2ec8307551d03eff51801e876e94af2d42b1e. Product executable is independently verified existing OPS03 candidate (embedded 48acf59acc6b1b3f828f0b1098dab94d46aafe4d, tree 928b2294d02bd7734fec10894738c8844f4f6c52, binary SHA256 aa4ea91bfc47751300148ef632e86204fd41a3b693c208854671a1621b5df34d). It is not presented as a newly built main binary. Local exact 78940c08 source comparison to candidate lists exactly eight changed paths, all eight blob IDs independently matched connector main 2ef3cf9; connector 78940c08→2ef3cf9 lists these plus docs only. 2ef3cf9→ece2ec8 adds only generated syntax-card text plus docs, no relevant compiler/migration/SDK/runtime logic. Exact compare and pin evidence included.

## Actual execution (no heavy Cargo; SEC05 owns the slot)

Fresh independent synthetic PostgreSQL 17.12 clusters at 127.0.0.1:55482 and :55484, UTF8, fsync/synchronous_commit on, explicit database identity and data_directory assertions, bind probe before launch, clean owned stoppage. No external/production service, provider or database accessed.

- CORE01/02: actual product service check for PostgreSQL, TypeScript/Python SDK gen both decimal and safe wire. Exact generated fingerprint parity per wire. UUID chain Account→Profile→Badge and numeric NumberRoot→NumberMiddle→NumberLeaf use UUID/bigint respectively at all three levels. SQL catalog proves all six non-null PKs, immediate child→parent FKs. Valid seeded UUID and integer 9007199254740993 preserved, physical duplicate and orphan inserts refused. Existing deployment plan unchanged/no review/steps. Safe binding TypeScript UUID string versus numeric number, generated Python UUID str versus numeric int. This is compiler/facts/SDK type/DDL marker proof, not actual generated SDK read calls.
- CORE03/04/08: valid idless JoinRow relation and keyword columns created via actual init. Invalid Ref target without explicit id yielded DEF.INVALID_DEFINITION/DEF.TYPE_MISMATCH on check, gen, init, migrate, serve (five expected exit1 cases), no generated output, same catalog and marker bytes after invalid commands. Existing valid UUID row and idless relation remain. Actual quoted keyword migration plan explicitly required review and classified order drop Destructive; acknowledged digest applied only on disposable synthetic fixture. Existing group value preserved, user backfilled to u, unapproved destructive operation never applied to any real data. Result columns group/id/user, unchanged idless relation, next plan no changes. Does not validate arbitrary malformed imported normalized facts; existing lib tests pending.

## Existing receipt non-duplication

The historical db7aae2 native documented receipt already executed foreign_shared_uniqueness, typed_id_columns, uuid_migration, adopt, online_backfill 7/7. New direct chain proof complements them; no need rerun uuid_migration/foreign_shared_uniqueness absent relevant change beyond additive new OPS03 module. Existing SEC04 exact a951514f native 10/10 includes expr_arith_http, direct bundle/compose, actual TS assertions; skip this equivalent HTTP target unless related source changes. No new result claimed for those older tests. No WBS/ledger/remote mutation or release.

## Remaining queued commands (NOT RUN)

run-remaining-core-tests.sh contains five stage groups, explicit locked offline toolchain, two-job limit, synthetic DB55485, start free ≥3 GiB and stop below 1.5 GiB, exact candidate source/tree guard. Must run only after root releases heavy Cargo slot; use a separately owned clean checkout (candidate source equivalence to 2ef3cf9 verified above) and the warmed own target; avoid concurrently writing target or changing any original retained CLI. If source updates require current main checkout, refresh pins and adjust explicit source/tree guard rather than bypass it. Groups:
- pure: v1 shared PK/reference/UUID/scalar/decimal/arithmetic; sema shared fixture; v5 scalar/decimal/arithmetic generation;
- migration: migrate --lib structure/identity namespace validations and legacy upgrade + four focused native migration targets;
- read: v2 shared PK column/reference/DDL namespace/scalar/decimal;
- write: v3 bounded effects/expr arithmetic/decimal/date (real PG lock concurrency, rollback, exact precision); explicitly not replacing the previously passed HTTP target;
- cli: service config/file boundaries, service and contract golden.
Prioritize migration + write after direct identity/namespace pass; pure and remaining SDK verification can follow without changing product semantics. Actual full stabilization or G02 DONE not claimed.

Root verified exact raw archive SHA256 `70e3386eba23e6f8b2d32f35e037af32f2949e73ec17f6994b05ad56698176a7` (45,725 bytes). Actual bounded native tests are separate from proposed locked batch; G02 stays IN_PROGRESS.
