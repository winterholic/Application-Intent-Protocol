# CLEAN-02 — paired disposable PostgreSQL fixture guard ownership

Status: partial purification; not a CLEAN-02 completion or native/RC claim.

Exact base: 6930db14d1e5b5572f2c4f9e4e7565b722181cc4 (tree 18fe7c30d793d95aefc96a8a863403ba29a362ea).
A retained port test had its own paired test/maintenance DSN identity checking on top of the ordinary reusable PostgreSQL test guard. The shared test-support module now owns that pairing; a caller supplies explicit dedicated fixture identities. The old port adapter retains its approved identities, names, and existing native callers. The base single-DSN validator and runtime product/admission behavior are unchanged.

Actual local Node test results:
- Base existing generic guard and retained port adapter: 10/10 PASS, SHA256 d08aa13ae98b3828e52a410528559f4a6431e352806e4e898a921826337885f6.
- Candidate same two files plus independent neutral measurement/catalog fixture tests: 14/14 PASS, no skips, SHA256 cc97a7dc44f49e60748181ebc2a93d0e302d863730f4b47204f07d37d2a5f2eb.
- Independent differential imported the original adapter from the base alongside the candidate, compared exact returned structures or exact exception code/name/message on 22 synthetic cases: 4 accepted, 18 refused, all 22 equal (SHA256 1a06ad60cd17bff63cb28808a54f8c7c454b5447dd46654469509625c617520c).
- Shell syntax and required WorkflowStructureTest 11/11 PASS; one additive Verify selector, existing selectors preserved.

No database connection was made for any of these pure guard tests. This removes a distinct duplicated test-support responsibility, not a production access-control change. Existing port-native, ORM, UI and RC assertions and old source ownership remain until their technical coverage has an independently executed equivalent. Full native/Worker/RC NOT_RUN for this change.
