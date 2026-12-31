# CLEAN-03 independent commissioned-series conditional projection

Partial technical verification, not legacy removal, complete CLEAN-03, or RC acceptance.

The new independently authored commissioning catalogue treats a designated
impression as a deliberate selection rather than a globally recalculated
maximum. It uses ordinary first-party declarative updates and physical
retirement, separate local edition dates, explicit source sequence and peer
catalogues. No custom worker, copied upstream source, UI, ORM, product
runtime, declaration grammar, permission or public contract changes.

## Correspondence and remaining distinctions

| Historical pointer invariant | Neutral actual case | Scope |
| --- | --- | --- |
| Non-current target retirement preserves designated pointers | Non-designated withdrawal + retire | Both pointers and sibling rows unchanged |
| Local designation but not global designation | Local-only withdrawal + retire | Only affected local projection changes |
| Both local and global designate target | Dual designation withdrawal + retire | Actual independent SQL fallback and coherent full metadata |
| Source sequence rather than creation chronology | Sparse sequence withdrawal + retire | Actual out-of-order Date values and sparse source sequence |
| No eligible fallback clears summary | Empty fallback withdrawal + retire | All global fields null, local selected null |
| Hidden parent with visible candidate / permitted candidate set | Uncommissioned alternative withdrawal + retire | Neutral catalogue excludes uncommissioned alternatives; original upstream hidden-context candidate rule and unordered allowed-set semantics NOT equivalent |
| Newer restoration advances summary | Higher sequence reinstate | Strict comparison |
| Older restoration preserves existing summary | Lower sequence reinstate | Current designation unchanged |
| Existing stale summary remains designated for older restoration | Preserve designated stale reinstate | Deliberately non-global-max prestate preserved |
| Restoration within noncommissioned parent | Uncommissioned reinstatement | Local selection changes; catalogue unchanged |
| Null local designation | Null local reinstate | Actual local SQL fallback |
| Null global designation | Null global reinstate | Explicit restoration initializes global summary |

The neutral issuance date is intentionally unchanged by withdrawal, and follows
the selected fallback upon physical retirement. This is not the original ORM's
stale-loaded relationship timestamp behavior. Moderation provenance, upstream
first-post semantics, ambiguous candidates, hidden-context policy, project
specific physical data and all original native/ORM/UI/Worker selectors remain
required. We do not claim their removal.

## Actual proof

Initial source checkpoint ffddc8b691330f81912e0eaf7ff625aeeb059f3d
(tree 0ad786c4068424ea4677c8ce47d50b95238a8cf9); first run 0/2 fixture
literal placeholder error, no product defect (SHA256
06dad4272eebde7ca3a9fb9ffbc89c9b1ace30d8174edd5d1a90f28caa15f081).
Corrected first native 2/2 both wires, 12 scenarios/wire, zero residue
(SHA256 175cb02fceba4de30e1021c027a7baf1f7a95f53d01120a99c4fdce55c27f47f).

Expanded fixture exact blob 1d02fc7d52fd1aede7e3a7ad6b00c7397283db7f
on source 9d43e35f36d0e54fce39683ffd7e4e20c3bbbb64 with previously verified
linked CLI 0431fb033baf7454426bebe60f9a45af0b5e29d1, tree
12289d8261f628a6509ea60ad5400a3e463f0092 SHA256
aff6faf0a9ff6621220c19b9bc0b8e1439cfa116b03adf2af7d74e1f12003ee1:
actual PostgreSQL17.12 `node --test --test-concurrency=1
product/tests/ordinary-commissioned-series-projection-native.test.mjs`
**2/2 PASS, no skips (17.32s)**, 18 cases per wire: six ordinary withdrawals,
six reinstatements and six physical retirements. Independent SQL fallback
and stable unrelated row snapshots; actual generated TS and Python read
parity across every case, exact one successful key per action, same-key
replay invariant, absent target refusal leaves domain state unchanged.
Final native SHA256 511ffd6153f51ece2c67ed7a7cb0ceb688d5fb59113cc94267efe3fa5010b37b;
zero non-system schemas after cleanup (residue SHA256
9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa).

Final exact current source composition on
202e29e2413c05222efd2319fae8a4f8b6ccc56a, tree
b00d30f1a897013020cfa19d8052059847ff1981: fixture blob unchanged.
Latest integrated runtime source 3ea2ce2a5d10b3d727be3a8b7c8a6f767d9bcc14,
tree 33f5ef6b14f226fdc52be4d18b8332e5fd02b97b, immutable SHA256
75881d9ba63104c2d810f580f8d2ce3b8fbc4ee04edf1f35985bcdd590ef0514.
Same exact command on fresh PostgreSQL17.12: **2/2 PASS, no fail/skip
(12.31s)**, all 18 cases per wire. Final raw SHA256
9e77786b9a2ef8adc7919e5cb44ad86589e0af50c5a0a65f1d0461fec0ffbfbc;
zero leftover non-system schemas, identical residue SHA, disposable cluster
stopped. One additive SDK Semantic E2E test selector; all existing selectors
unchanged. Required WorkflowStructureTest 11/11 PASS. Historical native
gate remains required and no full RC/Worker verification is claimed.
