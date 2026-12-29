# Shared identity create correctness — native formal layout
2026-12-29. The existing shared primary key is a supplied nonnullable foreign key, not a self-generated Id or Uuid. The compiler previously exempted every `id` from required fields, including ordinary internal create and expose create. Correct only this existing declared required-field rule, retain explicit database default allowance, no DDL/parser/runtime changes.

- Actual exact 152 scoped source blobs matched against candidate 11935e334d3ad4d9cbbe85119dad6b0abb546098. Baseline only exact prior sema restored. Rust 1.98.1 cached; isolated PostgreSQL 17.12; actual scoped dependency tuple checksums equal exact product root lock.
- Baseline 2/4 pass, 2 fail: compiler accepted missing shared ID; real raw INSERT PostgreSQL 23502 reproduced, actual native effect and ordinary direct bundle refuse, both parent states and all generated/shared rows unchanged after rollback. Explicit numeric/UUID shared IDs and generated identities pass existing live execution before change.
- Corrected 4/4 and actual 20 compiler omission patterns (2 shared kinds × 2 create declaration shapes × 5 forms), positive explicit/shared and generated facts equal across all five forms; declared database default remains.
- Corrected related actual native suite 9/9 including nullable assignment, visibility, UUID and new 4; existing semantic 9/9 including external database defaults, identity, references and UUID.
- Both ID wires, actual generated distinct IDs and shared rows persisted. No change to successful public surface, no live MySQL/worker or complete pinned RC claim.
- Raw libfile_12769e43ffa88191adaf8d728a9fe2f5 SHA256 d44abaf84224d6597e4f34902d0fb81190f32d252dde244df4ff143bf78bdec6.
