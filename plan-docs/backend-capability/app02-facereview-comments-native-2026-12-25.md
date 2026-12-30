# APP-02 current representative evidence — 2026-12-25

Scope: reuse checked-in synthetic FaceReview verification assets; no actual FaceReview deployment, app data, user records, remote mutation, real provider or worker. WBS stays IN_PROGRESS, no release. Main inspection SHA 98bb66213b05bfe783c412140aa58ce8d4ecd1b4; retained native executable source d0088adde91d7bcf629fe1287ba9f261b3ab5436, version 1.0.0, SHA256 943990adb92189ec3b8cb8ca149ee5f40028ee693f4e647adb29216eb180bce5. This is not a fresh build at current main. Comparison of native crate trees against current shows only objects.rs (stage cleanup canonical UUID v4) and its test differ; object upload/cleanup is not exercised by comments. Full native source pin list and diff included. Current TS/Python SDK runtime sources and SDK package README fetched from exact main where changed; overlay and fixture source unchanged. 209 actual file blobs independently checked against the exact current GitHub tree. Node24.24; isolated synthetic UTF8 PostgreSQL17.12, loopback 55494, fsync/synchronous_commit on, dedicated role/schema, no provider. Init guard >=3GiB.

## Actual result: current-compatible native slice
The exact historical external-adoption test (retained in [pre-retirement Git](https://github.com/winterholic/Application-Intent-Protocol/commit/a6452bea940c99a81b7300d287dbe4bb6c61fbc4)) passed 20/20 (19 subtests + parent) twice; final pass uses exact current SDK docs and runtime sources. Native service HTTP, generated TS/Python bindings and TS package installed offline; Python SDK directly imported from source as existing test specifies, NOT installed-wheel proof. Fixture signs local RSA tokens and uses test-only UUIDs. Source DB assertions prove:
- read-only UUID FK/default introspection; adopt-external plan has no business DDL; apply and repeat alreadyApplied; original video rows retained.
- TS/Python fingerprint parity and type protection; source role lock permission behavior.
- actual UUID comments create with trusted defaults and author UUID/name traversal; replay/idempotency mismatch.
- other user read but not edit; guest read not write; author spoof/deleted-video refusal; Unicode 1..500 and hidden defaults.
- edit atomicity/time/version/audit, concurrent one winner, denied bundle rollback.
- deleted video hides comments; lost-response same key recovers once; Python generated helper actual edit; soft delete retained storage and prevents edits; schema drift closes readiness and blocks writes.

The first two setup attempts were local incomplete checkout packaging inputs (contract lib, later LICENSE); retained failures, corrected without changing test, CLI, or assertions. No source defect inferred. PG stopped, own data discarded.

## Exact current adapter unit slice (NOT live stack)
76/76 Node unit tests pass directly using eight checked-in porting/facereview/ui-overlay test files (mock clients, fake transport/local source reads; no real browser/provider/MySQL). Cases include member profile bundle, password challenge mappings and 401/wire session renewal behavior; comment adapter, likes/bookmarks, home/category/personalized/recommended, video/detail/page/shape and view count; admin lists, actions, role/ID/refusal, approval job success/failure/cancel/timeout, dashboard host metric null semantics, signup trend windows. This does not establish those product flows on an actual backend.

## Definition-only slice (NOT execution)
CLI service check accepted original relational MySQL fixture and comments fixture; combined FaceReview MySQL + auth operations exactly as mysql_facereview_auth.rs format also accepted (27 worker extensions, required; 5 warnings). Auth operations alone intentionally a fragment lacking actor and separate invocation failed, as expected. Earlier plain aip check was wrong CLI entrypoint and log kept. Definition success is not a worker, login or migration result. Aggregate warnings are existing fixture advisories, not resolved; no claim of public count safety.

## Acceptance reach matrix
- Signup/login: portable auth adapter + combined definition only; real signup, login/password provider, token refresh against actual IdP, email delivery and account creation remain unverified here. Signup trend is NOT signup.
- Profile: mock member profile atomic bundle/favorites and MyPage adapters; actual profile lifecycle not rerun.
- Review: synthetic PG comments CRUD/replay/visibility/version authorization actual; no full video rating/watch/emotion, native MySQL comment parity or original site UI.
- Recommendation: mock UI adapter and checked definition only; real recommendation/oracle parity, pool worker/cache/Mongo/provider not rerun.
- Ranking: no current ranking journey, no rank parity claim.
- Admin: mock adapter/list/approval/dashboard coverage; no real native worker approval (historical Oct job and prior Dec BAD_VALUE are separate), system/dummy/trending workflows remain unverified.
- Existing data migration: actual synthetic PG introspect/adopt-external no business-table DDL and retention; this is adoption, not migrating original MySQL or any real dataset. No current end-to-end MySQL actual legacy data adapter verification.

Prior product/VERIFICATION.md and previously checked-in MySQL fixture docs establish slice-specific historical evidence; do not substitute those for this run or original app lifecycle. The existing README describes old adapter limitations at historical slices; current combined fixture declares worker extensions, but they were not executed. No WBS/remote promotion.

Raw archive libfile_06bff5ef3ed88191a0a99788bfaae3b9 (153,590 B SHA-256 e260a6c00b3a4381a6439979aabb7b9caa3c71eb3e8564f8bfd28f935f04a25a), root ZIP verified. APP02 remains IN_PROGRESS.
