# CLEAN-03: retire redundant combined pure application-specific manifest selector (2026-12-31)

After independent technical assertion crosswalk in CLEAN-03-independent-manifest-crosswalk-2026-12-31.md landed at mainc9ef6b4c471d9894238a8dfa3e492950649785ca, replace only the redundant required pure application-specific combined manifest test step. The test, its helper, other upstream-specific source, every original native/ORM/UI selector, required workflow identity and all independent pure/native cases remain. Historical command spelling and source format are intentionally distinct from independent neutral fixture semantics. There is no product code, public contract, release-policy or runtime change, and no generic product importer/API claim.

Actual paired tests after candidate workflow edit:
- Original combined manifest exact historical test blob69a8a803a52475b4df9ef6902d4224d19e933c43: 36/36 PASS (log SHA256 deecc7b4c9ce7e96ff0c324da3e192d0a774925fc649aaa49ba291a334b66050).
- Independent complete required portable21/21 PASS, exact main test blobs: manifest10cc3c3afb72e8a61d191fb5d9c2806f2d2f3de9, targeted f88780d278544ef703f61864601dbaaf8b745e8c, reference480289b23e1ae7a5ae8b3b15f8d2170664630adf, envelopec8c771d4a07a3ed50d645765ebbca176ba810e75 (log d91ea7aa9624e1d7ffe44ac0412fa6284933baac46368e9b9890d14ad62b84de).
- WorkflowStructureTest11/11 PASS (02f0c41acaa4112d29be7eda3a2c5eca99c9217e408f71b0197f195fe7489a9b). Exact workflow blob4779c036120ab4d7ef479ad6b120162dd05a1b06; structure d44e460350c40f5ddb58b13d2906896d9000c52c now explicitly pins all four historical native paths as well as the six independent native and four pure selectors and absence of redundant old combined pure step.
- Actual ordinary PostgreSQL17.12 both-wire implementation evidence retained in prior receipt and calibration reference crosswalk (native pair/lock/state/rollback/replay). No additional native execution claimed in this workflow-only package.

Full hosted RC/MySQL/official release NOT_RUN and RELEASE_BLOCKED remain. Source deletion not authorized by this package; remaining upstream-specific native/ORM/UI gates and importer dependencies are real.
