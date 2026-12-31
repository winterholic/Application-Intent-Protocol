# CLEAN-03: final independent receipt/reference manifest crosswalk (2026-12-31)

This package strengthens the independent calibration-reference fixture with declared complete source census, two independent specimen metadata facts (retained and calibrated), and exact raw sequence last/consumed binding, including when effective next ID is equal. It does not change AIP product code, remove the old combined selector, or claim general importer support. Reference review does not attest actual upstream source provenance.

Actual PostgreSQL17.12 disposable UTF8 native2/2 both wires, composite CLI main5a69967c78154addbe5b2a59fecce37d84a285be treeca33a16da38a68c304d5581a7af5bed168989c4e SHA256 06259c172ae9d5720d62942b586aad7e828e07f684ab7442d52c7187e6e32ac3. Runtime unchanged at fixture baseca2f641d1482e297f042f442d30f213ebf2fe9b4. Actual raw server stderr target-schema and facts-digest mismatch, shared writer lock, each specimen metadata drift, stale native allocation, and raw sequence last180/consumed=true vs last181/false (both effective next181) rejected before writes. Rollback after pointer writes leaves physical state exact. SDK series, samples with both flags and receipts match SQL after restart; native receipt allocations181/182, effective next183, three designated references including archived uncalibrated sample and native series, exact no-op replay. Zero residual non-system schemas; DB stopped. A first strengthened run discovered fixture snapshot ordering accidentally followed the newly added alphabetically first metadata key instead of explicit UUID; corrected fixture-only canonical order, reran both native wires. No product effect.

## Exact results
- Combined independent portable21/21 PASS (987436ed2bf6adb186bf7afd68a1f01ebce5c98d6da8e7c0b1f8ab8a0fc37254).
- Actual native2/2 PASS (30eb816629ef1eb870993601836f8ba80b3012627cc95fe67fd99a80fcdbd682).
- Original combined pure36/36 PASS, exact old blob69a8a803a52475b4df9ef6902d4224d19e933c43 unchanged (f0150880cfa015844ef6d177a28e3865c83810ec842d77caf8e89360bead068d).
- Required WorkflowStructureTest11/11 PASS (9d5e7d20262154f550a08377773873ff3b6a166f66334c0da841c95da87c317b).
- Exact tested new blobs: app a1f595eb147c53c3d95110451e5330dceb3c85f3; reference planner 71335f4910a059ae2b6fc197569f697ffdd24cd8; reference pure 480289b23e1ae7a5ae8b3b15f8d2170664630adf; native 19f9ac8e93f73388fa8e9a7fd976e5f743ff9be5; review envelope pure c8c771d4a07a3ed50d645765ebbca176ba810e75.

## Assertion-level technical crosswalk
R1–R8 are ordered grouped tests in review-envelope.test.mjs; A1–A6 ordered tests in reference-designations.test.mjs; T1–T4 in targeted-manifest.test.mjs; M1–M3 in manifest.test.mjs. N-R is the actual independent targeted UUID receipt import (earlier paired legacy/new evidence); N-A is both-wire actual final reference installation above. Different domain, input envelope, IDs and metadata intentionally mean no upstream-app-specific API equivalence claim.

| Original pure assertion | Independent evidence |
| --- | --- |
| inverse_uuid_order_keeps_explicit_source_ids_and_source_high_water | R1 source31/240 independent of UUID; high-water700, no input mutation, no activation; N-R actual persisted source historical ordinals. |
| exact_replay_is_noop_and_never_lowers_generator | R2 replay no inserts/links and floor1000; M1; N-R/N-A physical no-op. |
| existing_mapping_can_be_linked_without_reinsertion | R2 partial mapping produces only missing insert and links; T1/T2 and N-R actual. |
| manifest_order_does_not_change_digest | R1 reversed source/inventory exact digest; A4 independent canonical arrays. |
| snapshot_and_source_high_water_are_bound_to_digest | R3 separate source declaration high-water change; R5 consumed flag changes digest; T1 snapshot binding. |
| duplicate_ids_and_uuids_are_rejected | R4 duplicate ordinal/reading; M2. |
| unknown_or_missing_posts_are_rejected_including_unmapped_published_rows | R4 missing/extra/outside eligible inventory; T2. |
| drafts_cannot_be_claimed_as_source_saved_posts | R4 noneligible sample explicitly refused; distinct archive status in A1/A2. |
| source_namespace_revision_and_high_water_must_match | R3 independent collection, edition and high-water mismatch rejection. |
| high_water_must_cover_manifest_ids | R3 source receipt above declared high-water refused. |
| existing_id_or_uuid_pair_cannot_be_reassigned | R4 conflicting reading or order rejection; T2. |
| link_must_match_the_reverse_mapping | R4 missing/wrong reverse mapping; T2/N-R. |
| unclaimed_or_dangling_existing_mapping_is_rejected | R4 noneligible and outside physical inventory rejection. |
| ids_are_positive_int64_and_uuids_are_canonical | R5 noncoercing canonical decimal strings, UUID case-sensitive; A5 signed64 limits. |
| unknown_fields_duplicate_snapshot_rows_and_exhausted_sequence_rejected | R3 unknown header, R4 duplicate physical inventory, R5 exhaustion; A5. |
| json_duplicate_keys_are_rejected | R7 duplicate top-level/equivalent escaped nested keys, actual CLI process with zero stdout. |
| empty_source_has_no_mapping_and_never_authorizes_allocation | R6 no core mapping, floor1, explicit false allocation/activation. |
| generator_and_published_metadata_must_not_coerce_strings_or_bools | R4/R5 strict eligibility, generator last and consumed; A2 both independent specimen bits. |
| duplicate_existing_reverse_mapping_is_rejected | R4 duplicate mapping and T2 reverse consistency. |
| deleted_source_id_high_water_and_preexisting_sequence_gap_are_preserved | R3 high-water update and generator1001 floor; T4/N-R exact sequence behavior. |
| cli_is_stdin_only_and_fails_without_partial_plan | R7 actual stdin runner success and strict failed shape/invalid JSON/overflow/extra argv all zero stdout. |
| explicit_nonminimum_hidden_unpublished_pointer_maps_and_replay_is_noop | A1 independently designated archived uncalibrated specimen174, not earliest receipt11; N-A exact stored/read/replay, source provenance false. |
| source_post_ids_above_declared_post_high_water_are_rejected | A2 source specimen181 > high-water180 refused. |
| topic_id_space_is_not_bounded_by_post_high_water | A1 collection600 > specimen high-water180 valid. |
| inventory_is_a_separate_complete_identity_source_and_is_digest_bound | A2 declared census and map coverage, missing physical/identity or either metadata mismatch refused; A4 changed flags alter digest; N-A each live metadata drift refused. |
| null_missing_unmapped_duplicate_cross_topic_and_conflicting_links_reject | A2 null/missing/duplicate reference and map coverage, cross-collection membership, conflicting and duplicate current reference. |
| native_reply_and_topic_are_allowed_only_with_post_order_native_evidence | A3 actual ordinary native records above high-water, new series needs existing designation; N-A real generated receipt creates. |
| extra_unmapped_imported_row_is_not_misclassified_as_native | A3 extra physical specimen with sequence179 <= imported high-water refused. |
| extra_target_post_without_native_allocator_evidence_is_rejected | A3 extra physical specimen without receipt refused. |
| extra_native_topic_without_existing_pointer_is_rejected | A3 extra native collection without existing reference refused. |
| native_snapshot_change_invalidates_plan_and_replay_preserves_native_rows | A4 native additions change approval; A6 pointer-only SQL; N-A stale physical snapshot actual rejection, native rows preserved, no-op replay. |
| target_identity_and_current_snapshot_are_digest_bound | A4 target installation/schema/database/definition/structure and physical observations bind; N-A actual wrong schema and definition refusal. |
| allocator_is_snapshot_bound_and_must_be_ahead_of_existing_orders | A3/A4/A5 actual high-water/next metadata checks; N-A same-effective-next distinct raw state refused. |
| next_allocator_value_must_exceed_source_high_water_and_existing_orders | A3/A5 exact threshold, raw last/consumed, exhausted max; N-A actual next183. |
| pointer_apply_sql_rechecks_and_writes_only_missing_links | A6 target/snapshot/fence/order and UPDATE-only designations, no insert/delete/sequence operations; N-A real shared lock, stale snapshot and rollback, unchanged raw allocator. |
| both_cli_modes_require_explicit_first_posts_flag | R7/R8 explicit separate order/reference mode, cross-mode envelope rejected, no partial output. New independent fixture does not emulate old command spelling. |

## Decision boundary
All 36 old pure assertion intentions have corresponding independent fixture evidence, with stronger actual PG effect proof for ordinary semantics. Distinct upstream literal source formats and original commands intentionally remain in historical port source, not the product. This crosswalk supports independent reviewer assessment of the combined pure selector; no selector removal in this package. Current required original native pointer/order/ORM/UI and source-specific boundaries are distinct and remain. Full hosted RC/MySQL/official release NOT_RUN, RELEASE_BLOCKED.
