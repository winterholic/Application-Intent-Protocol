# Instrument record retention

Independent calibration retention example with participant-local packet annotations, bounded reviewer cleanup, and administrative technician retirement. Duplicate packet metadata is visible to the two participating labs, but annotations are owner-scoped; submitting a packet intentionally creates an annotation in the receiving lab's copy. The compiler notes the intentional asymmetric write/read scope.

Actual native tests verify explicit audited dependent deletes, review batch limit and rollback, nonself retirement, referential refusal and unaffected records. The fixture declares a conservative policy and does not implement a general multi-hop importer or nullable-reference migration.
