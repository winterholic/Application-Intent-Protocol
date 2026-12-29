# Actual native keyed input preflight parity — 2026-12-29

Exact source ed8fd18688695142d51f2416c6e2f39f6aeb30bb, current baseline53a87128, 144/144 exact current formal source/fixtures independently materialized (138 exact cache +6 fetched, 2 old exact changed source blobs). Existing native keyed SQL binding validation extracted into read-owned pure helper reused by existing worker validate_operation only authoritative nativePlan.kind keyed. SQL projection body, storage binding domain, public auth/row checks, ordinary worker Legacy input behavior unchanged. No SQL execution or provider/authorization claim.

Actual linked baseline1/2: three Legacy long/padded digit IDs accepted by worker offline validator but existing native planner rejects WIRE.BAD_VALUE. UUID and record shape controls pass. Candidate2/2 actual all three ID wires, preserves ordinary worker Legacy acceptance and existing positive/negative bounds. Existing native keyed read planner4/4 and worker value regression8/8 actual linked. Rust1.98.1 offline explicit 10-formal-crate workspace. Exact root disjoint integrate with verified upsert and Decimal paths, no product contract/release status change. Full pinned RC and real DB for this pure input scope NOT_RUN.

Raw private Library libfile_a0ac50b8e9b88191b5214ea300fe8ee1 SHA256 13af5d1146b292b03846f30f7ac82a971c341ae6faab2c16bf12266d4319ee8a.
