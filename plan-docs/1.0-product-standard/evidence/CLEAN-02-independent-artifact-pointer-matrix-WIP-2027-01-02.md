# CLEAN-02/03: neutral conditional artifact pointer matrix, before integration

Base 889830a096eee63287b6916f8dd5e97b8d8be472. Reuses exact existing `product/tests/fixtures/ordinary-artifact-projection/app.aip` blob c7c100ce54e10004d0688043c07f44dff5022995 unchanged. Independent museum data model and new matrix; no source or oracle copied from historical applications. Existing ordinary artifact, receipt and intake native tests remain unchanged.

Historical `porting/flaskbb/tests/post-order-pointer.test.mjs` has six fixture-specific cases. Generic reusable contract coverage and app-specific compatibility are different:

| Existing historical behavior | Independent artifact matrix technical assertion | Conservation boundary |
|---|---|---|
| Non-last child keeps stored parent and container projections | nonpointer: both independently seeded pointers unchanged, whole exact rows including timestamp; hold and destroy | generic equivalent |
| Parent-head but not container-head | edition-only: edition pointer changes, hold keeps independent issue timestamp / destroy selects fallback capture, exact untouched channel fields | generic equivalent; source-specific stale ORM relationship date retained in historical test |
| Both pointer conditions match; fallback by source ordinal independent of date | both: different scanner, credit, title, pointer and timestamp all change; multiple candidates make receipt ordering distinct from capture-time ordering; edition independently selects own highest available receipt | generic equivalent; historical allowed unordered candidate sets are not recast as deterministic AIP rule |
| Multiple possible candidates for upstream unordered collection | both/release-boundary: explicit ordered selection with multiple distinct candidates; deterministic exact expected local projection | historical unordered ORM set and stale-date expectations deliberately remain required |
| No eligible container candidate clears all five fields | empty-eligible: held sibling and unreleased alternative excluded; all five nullable channel fields and edition preview become null; hold preserves issue timestamp, destroy nulls it | generic equivalent for neutral declared semantics |
| Hidden parent with visible child may still qualify for historical forum selection | release-boundary: explicit released-parent condition; higher-order unreleased scan cannot override eligible released choice | not equivalent to old app policy; keep exact historical case |
| Authorization, absent target, sibling/unrelated rows, same-key replay | Both actions/ID wire modes: exact wrong-role WIRE.FORBIDDEN and all resources unchanged; missing target refused; all unrelated editions/channels/scans, register/recorder/actor rows unchanged; exact target flag or removal and replay unchanged; generated TS projections | generic assertions preserved; old moderator-specific metadata stays historical |

Four tests (hold/destroy × decimal/safe), five independently seeded cases each. Distinct input records and literal expected targets, not an expected-value algorithm duplicating runtime. Native full snapshot and exact full instant verification rather than date slicing. Existing historical selector and fixture remain required because application-specific parity is not fully neutralizable; do not relabel their semantics as generalized product contracts or delete this dependency. After actual passes, independent matrix is eligible for the ordinary native product lane, not a claim of full project removal.

V8 stripped JS body syntax checked ONLY. Native compile/PG/SDK, independent review and residue NOT_RUN. No workflow change, production code change, or release claim.
